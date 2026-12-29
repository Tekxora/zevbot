//! Authenticated bridge between `botd` and paired native ZevBot Desktop agents
//! (`zev-desktop-agent` on macOS Intel/Apple Silicon & Windows x64).
//!
//! Endpoints:
//! - GET  /api/desktop/nodes   -> list connected desktop machines & capabilities
//! - GET  /api/desktop/connect -> WebSocket bridge for `zev-desktop-agent`
//! - GET  /api/desktop/policy  -> read saved Computer Control policy
//! - PUT  /api/desktop/policy  -> update Computer Control policy & push to connected nodes
//! - POST /api/desktop/execute -> execute an OS action on a connected desktop node

use crate::{AppState, db::Db, owner_auth, owner_request};
use axum::{
    Json,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

const POLICY_PREF_KEY: &str = "desktop_computer_control_policy";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionLevel {
    Allow,
    Ask,
    Deny,
}

impl Default for PermissionLevel {
    fn default() -> Self {
        Self::Ask
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ComputerControlPolicy {
    pub always_allow_all: bool,
    pub files_read_write: PermissionLevel,
    pub files_delete_move: PermissionLevel,
    pub external_apps: PermissionLevel,
    pub mouse_keyboard: PermissionLevel,
    pub screen_capture: PermissionLevel,
    pub shell_commands: PermissionLevel,
    pub keep_floating_avatar_on_close: bool,
    pub avatar_x: Option<f64>,
    pub avatar_y: Option<f64>,
}

impl Default for ComputerControlPolicy {
    fn default() -> Self {
        Self {
            always_allow_all: false,
            files_read_write: PermissionLevel::Ask,
            files_delete_move: PermissionLevel::Ask,
            external_apps: PermissionLevel::Ask,
            mouse_keyboard: PermissionLevel::Ask,
            screen_capture: PermissionLevel::Ask,
            shell_commands: PermissionLevel::Ask,
            keep_floating_avatar_on_close: true,
            avatar_x: None,
            avatar_y: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DesktopNodeSummary {
    pub node_id: String,
    pub hostname: String,
    pub os: String,
    pub arch: String,
    pub version: String,
    pub connected_at_ms: i64,
    pub policy: ComputerControlPolicy,
}

struct ConnectedNode {
    summary: DesktopNodeSummary,
    tx: mpsc::UnboundedSender<String>,
}

struct BridgeRegistry {
    nodes: HashMap<String, ConnectedNode>,
    pending: HashMap<String, oneshot::Sender<Value>>,
}

impl BridgeRegistry {
    fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            pending: HashMap::new(),
        }
    }
}

fn registry() -> &'static Mutex<BridgeRegistry> {
    static REG: OnceLock<Mutex<BridgeRegistry>> = OnceLock::new();
    REG.get_or_init(|| Mutex::new(BridgeRegistry::new()))
}

pub fn load_policy(db: &Db) -> ComputerControlPolicy {
    let raw = db.permission(POLICY_PREF_KEY, "");
    if raw.is_empty() {
        return ComputerControlPolicy::default();
    }
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_policy(db: &Db, policy: &ComputerControlPolicy) -> Result<(), String> {
    let encoded = serde_json::to_string(policy).map_err(|e| e.to_string())?;
    db.set_permission(POLICY_PREF_KEY, &encoded)
        .map_err(|e| e.to_string())
}

pub fn list_connected_nodes() -> Vec<DesktopNodeSummary> {
    let reg = registry().lock().unwrap();
    reg.nodes.values().map(|n| n.summary.clone()).collect()
}

/// Dispatches an action to a connected desktop node (defaults to first connected node if `node_id` is None).
pub async fn dispatch_to_node(
    node_id: Option<&str>,
    action: Value,
    approved_by_user: bool,
    timeout_secs: u64,
) -> Result<Value, (StatusCode, String)> {
    let request_id = format!("req-{}", crate::short_id());
    let (resp_tx, resp_rx) = oneshot::channel::<Value>();
    let target_tx = {
        let mut reg = registry().lock().unwrap();
        let node = match node_id {
            Some(id) if !id.trim().is_empty() => reg.nodes.get(id),
            _ => reg.nodes.values().next(),
        };
        let Some(node) = node else {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "No ZevBot Desktop node is currently connected. Open ZevBot Desktop on your Mac or Windows PC.".into(),
            ));
        };
        let tx = node.tx.clone();
        reg.pending.insert(request_id.clone(), resp_tx);
        tx
    };

    let payload = json!({
        "type": "execute",
        "request_id": request_id,
        "action": action,
        "approved_by_user": approved_by_user,
    });

    if target_tx.send(payload.to_string()).is_err() {
        registry().lock().unwrap().pending.remove(&request_id);
        return Err((StatusCode::BAD_GATEWAY, "Desktop node disconnected".into()));
    }

    match tokio::time::timeout(Duration::from_secs(timeout_secs.clamp(2, 300)), resp_rx).await {
        Ok(Ok(val)) => Ok(val),
        Ok(Err(_)) => Err((StatusCode::BAD_GATEWAY, "Desktop node closed before replying".into())),
        Err(_) => {
            registry().lock().unwrap().pending.remove(&request_id);
            Err((StatusCode::GATEWAY_TIMEOUT, "Desktop action timed out".into()))
        }
    }
}

pub async fn get_nodes() -> Json<Value> {
    Json(json!({ "nodes": list_connected_nodes() }))
}

pub async fn get_policy(State(app): State<AppState>) -> Json<ComputerControlPolicy> {
    Json(load_policy(&app.db))
}

pub async fn put_policy(
    State(app): State<AppState>,
    Json(policy): Json<ComputerControlPolicy>,
) -> Response {
    if let Err(e) = save_policy(&app.db, &policy) {
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))).into_response();
    }
    let sync_msg = json!({ "type": "sync_policy", "policy": policy }).to_string();
    {
        let mut reg = registry().lock().unwrap();
        for node in reg.nodes.values_mut() {
            node.summary.policy = policy.clone();
            let _ = node.tx.send(sync_msg.clone());
        }
    }
    Json(json!({ "ok": true, "policy": policy })).into_response()
}

#[derive(Deserialize)]
pub struct ExecuteRequest {
    #[serde(default)]
    pub node_id: Option<String>,
    pub action: Value,
    #[serde(default)]
    pub approved_by_user: bool,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

pub async fn execute(Json(body): Json<ExecuteRequest>) -> Response {
    match dispatch_to_node(
        body.node_id.as_deref(),
        body.action,
        body.approved_by_user,
        body.timeout_secs.unwrap_or(60),
    )
    .await
    {
        Ok(res) => Json(res).into_response(),
        Err((status, msg)) => (status, Json(json!({ "error": msg }))).into_response(),
    }
}

pub async fn connect_ws(
    State(app): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if let Err(err) = owner_request(&headers) {
        return err.into_response();
    }
    if owner_auth::enabled() && !owner_auth::authorized(&headers, true) {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "Sign in required" }))).into_response();
    }
    ws.on_upgrade(move |socket| handle_agent_socket(app, socket))
}

async fn handle_agent_socket(app: AppState, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let mut registered_id: Option<String> = None;

    let writer = tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if sink.send(Message::Text(msg.into())).await.is_err() {
                break;
            }
        }
    });

    while let Some(Ok(frame)) = stream.next().await {
        let Message::Text(txt) = frame else {
            if matches!(frame, Message::Close(_)) {
                break;
            }
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(&txt) else {
            continue;
        };
        match val.get("type").and_then(|v| v.as_str()).unwrap_or("") {
            "register" => {
                let node_id = val
                    .get("node_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("node-{}", crate::short_id()));
                let saved_policy = load_policy(&app.db);
                let summary = DesktopNodeSummary {
                    node_id: node_id.clone(),
                    hostname: val.get("hostname").and_then(|v| v.as_str()).unwrap_or("Desktop").to_string(),
                    os: val.get("os").and_then(|v| v.as_str()).unwrap_or("unknown").to_string(),
                    arch: val.get("arch").and_then(|v| v.as_str()).unwrap_or("unknown").to_string(),
                    version: val.get("version").and_then(|v| v.as_str()).unwrap_or("0.1.0").to_string(),
                    connected_at_ms: chrono::Utc::now().timestamp_millis(),
                    policy: saved_policy.clone(),
                };
                registry().lock().unwrap().nodes.insert(
                    node_id.clone(),
                    ConnectedNode { summary, tx: tx.clone() },
                );
                registered_id = Some(node_id.clone());
                let _ = tx.send(json!({ "type": "registered", "node_id": node_id }).to_string());
                let _ = tx.send(json!({ "type": "sync_policy", "policy": saved_policy }).to_string());
            }
            "policy_updated" => {
                if let Some(p_val) = val.get("policy") {
                    if let Ok(policy) = serde_json::from_value::<ComputerControlPolicy>(p_val.clone()) {
                        let _ = save_policy(&app.db, &policy);
                        if let Some(ref id) = registered_id {
                            if let Some(node) = registry().lock().unwrap().nodes.get_mut(id) {
                                node.summary.policy = policy;
                            }
                        }
                    }
                }
            }
            "action_result" => {
                if let Some(req_id) = val.get("request_id").and_then(|v| v.as_str()) {
                    let waiter = registry().lock().unwrap().pending.remove(req_id);
                    if let Some(tx_resp) = waiter {
                        let _ = tx_resp.send(val);
                    }
                }
            }
            _ => {}
        }
    }

    if let Some(id) = registered_id {
        registry().lock().unwrap().nodes.remove(&id);
    }
    writer.abort();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_policy_serializes_cleanly() {
        let p = ComputerControlPolicy::default();
        assert!(!p.always_allow_all);
        assert!(p.keep_floating_avatar_on_close);
        let json = serde_json::to_string(&p).unwrap();
        let back: ComputerControlPolicy = serde_json::from_str(&json).unwrap();
        assert_eq!(p, back);
    }

    #[tokio::test]
    async fn dispatch_without_connected_node_returns_service_unavailable() {
        let res = dispatch_to_node(
            Some("missing-node-id"),
            json!({"action": "display_info"}),
            false,
            5,
        )
        .await;
        assert!(res.is_err());
        assert_eq!(res.unwrap_err().0, StatusCode::SERVICE_UNAVAILABLE);
    }
}
