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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

const POLICY_PREF_KEY: &str = "desktop_computer_control_policy";
const PAIRED_PREF_KEY: &str = "desktop_paired";

/// A desktop app has connected at some time, so bots get the `desktop_control` tool.
static PAIRED: AtomicBool = AtomicBool::new(false);

/// The agent pings every 25 seconds; a computer silent for longer than this is asleep or gone.
const SILENT: Duration = Duration::from_secs(80);
/// The longest one action may take, a little under what the agent itself allows.
const MAX_WAIT_SECS: u64 = 300;

const NOT_CONNECTED: &str = "The owner's computer is not connected. The ZevBot app must be open and signed in on their Mac or Windows PC.";

pub fn start(db: &Db) {
    if db.permission(PAIRED_PREF_KEY, "") == "yes" {
        PAIRED.store(true, Ordering::Relaxed);
    }
}

pub fn paired() -> bool {
    PAIRED.load(Ordering::Relaxed)
}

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
                NOT_CONNECTED.into(),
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

    match tokio::time::timeout(Duration::from_secs(timeout_secs.clamp(2, MAX_WAIT_SECS)), resp_rx).await {
        Ok(Ok(val)) => Ok(val),
        Ok(Err(_)) => Err((StatusCode::BAD_GATEWAY, "Desktop node closed before replying".into())),
        Err(_) => {
            registry().lock().unwrap().pending.remove(&request_id);
            Err((StatusCode::GATEWAY_TIMEOUT, "Desktop action timed out".into()))
        }
    }
}

/// What the owner's Computer Control settings say about one action.
pub fn permission_for(policy: &ComputerControlPolicy, action: &str) -> PermissionLevel {
    if policy.always_allow_all {
        return PermissionLevel::Allow;
    }
    match action {
        "display_info" | "list_nodes" | "app_list_running" | "check_os_permissions" => PermissionLevel::Allow,
        "file_read" | "file_write" | "file_list" | "file_search" => policy.files_read_write,
        "file_delete" | "file_move" => policy.files_delete_move,
        "app_open" | "app_focus" | "app_quit" => policy.external_apps,
        "screen_capture" => policy.screen_capture,
        "mouse_move" | "mouse_click" | "mouse_drag" | "mouse_scroll" | "keyboard_type" | "keyboard_hotkey" => policy.mouse_keyboard,
        "shell_exec" => policy.shell_commands,
        _ => PermissionLevel::Ask,
    }
}

/// One action on the owner's own computer, for chat and calls alike: checks the Computer Control
/// settings, asks the owner where they say to, then runs it.
pub async fn control(
    app: &AppState,
    bot_id: &str,
    action: &str,
    node_id: Option<&str>,
    mut params: Value,
) -> Result<Value, String> {
    if action.is_empty() {
        return Err("Missing desktop_control action".into());
    }
    if action == "list_nodes" {
        let nodes = list_connected_nodes();
        return Ok(json!({ "nodes": nodes, "count": nodes.len() }));
    }
    if !params.is_object() {
        return Err("Action parameters must be a JSON object".into());
    }
    params["action"] = json!(action);
    match permission_for(&load_policy(&app.db), action) {
        PermissionLevel::Allow => {}
        PermissionLevel::Deny => {
            return Err(format!("Desktop action '{action}' is denied by the owner's Computer Control settings. Do not try another way."));
        }
        PermissionLevel::Ask => {
            // Asking for a computer that is not there would only waste the owner's answer.
            if list_connected_nodes().is_empty() {
                return Err(NOT_CONNECTED.into());
            }
            let title = format!("Allow '{}' on your computer?", action.replace('_', " "));
            if !app.approve(bot_id, crate::runner::Action::Computer, &title, Some(&params.to_string())).await {
                return Err("The owner denied this desktop action, or the request expired. Do not retry without a new instruction.".into());
            }
        }
    }
    let wait = match action {
        "shell_exec" => params["timeout_secs"].as_u64().unwrap_or(60).saturating_add(10),
        _ => 60,
    };
    let reply = dispatch_to_node(node_id, params, true, wait).await.map_err(|(_, e)| e)?;
    if reply["ok"] == false {
        return Err(reply["error"].as_str().unwrap_or("The action failed on the computer").to_string());
    }
    Ok(reply["data"].clone())
}

/// Takes the picture out of a `screen_capture` result, so it is shown and not sent as text.
pub fn take_picture(result: &mut Value) -> Option<(String, Vec<u8>)> {
    use base64::Engine as _;
    let encoded = result.as_object_mut()?.remove("base64")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded.as_str()?).ok()?;
    Some((result["mime_type"].as_str().unwrap_or("image/png").to_string(), bytes))
}

pub fn tool() -> Value {
    json!({"type":"function","function":{
        "name": "desktop_control",
        "description": "The owner's OWN Mac or Windows computer, through the ZevBot app on it. Use it only when they ask for something on their computer; your own browser and shell are separate. For screen work: screen_capture, then mouse and keyboard with x and y in that picture's pixels, then screen_capture again to check. Prefer app_open (url or file in args), keyboard_hotkey and file or shell actions over clicking. Never type passwords or payment details.",
        "parameters": {"type":"object","additionalProperties":false,"required":["action"],"properties":{
            "action":{"type":"string","enum":["list_nodes","screen_capture","mouse_move","mouse_click","mouse_drag","mouse_scroll","keyboard_type","keyboard_hotkey","app_open","app_focus","app_quit","app_list_running","file_read","file_write","file_list","file_search","file_move","file_delete","shell_exec","check_os_permissions"]},
            "node_id":{"type":"string","description":"Only with several computers, from list_nodes."},
            "x":{"type":"integer"},"y":{"type":"integer"},
            "button":{"type":"string","enum":["left","right"]},"double":{"type":"boolean"},
            "from_x":{"type":"integer"},"from_y":{"type":"integer"},"to_x":{"type":"integer"},"to_y":{"type":"integer"},
            "dx":{"type":"integer"},"dy":{"type":"integer","description":"Lines; negative scrolls down."},
            "text":{"type":"string"},
            "keys":{"type":"array","items":{"type":"string"},"description":"e.g. [\"cmd\",\"t\"], [\"enter\"]"},
            "app":{"type":"string"},"args":{"type":"array","items":{"type":"string"}},
            "path":{"type":"string"},"content":{"type":"string"},"append":{"type":"boolean"},
            "query":{"type":"string"},"from":{"type":"string"},"to":{"type":"string"},"recursive":{"type":"boolean"},
            "command":{"type":"string"},"cwd":{"type":"string"},"timeout_secs":{"type":"integer","maximum":280},
            "display":{"type":"integer","description":"Screen number, 1 is the main one."}
        }}
    }})
}

pub async fn get_nodes() -> Json<Value> {
    Json(json!({ "nodes": list_connected_nodes() }))
}

pub async fn get_policy(State(app): State<AppState>) -> Json<ComputerControlPolicy> {
    Json(load_policy(&app.db))
}

pub async fn put_policy(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(policy): Json<ComputerControlPolicy>,
) -> Response {
    if let Err(err) = owner_request(&headers) {
        return err.into_response();
    }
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

pub async fn execute(headers: HeaderMap, Json(body): Json<ExecuteRequest>) -> Response {
    if let Err(err) = owner_request(&headers) {
        return err.into_response();
    }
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
    ws.on_upgrade(move |socket| handle_agent_socket(app, headers, socket))
}

async fn handle_agent_socket(app: AppState, headers: HeaderMap, socket: WebSocket) {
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

    while let Ok(Some(Ok(frame))) = tokio::time::timeout(SILENT, stream.next()).await {
        // Signing out or ending the session cuts the computer off too, within one ping.
        if owner_auth::enabled() && !owner_auth::authorized(&headers, true) {
            break;
        }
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
                if !PAIRED.swap(true, Ordering::Relaxed) {
                    let _ = app.db.set_permission(PAIRED_PREF_KEY, "yes");
                }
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
        // The same computer may have connected again already; that newer connection stays.
        let mut reg = registry().lock().unwrap();
        if reg.nodes.get(&id).is_some_and(|n| n.tx.same_channel(&tx)) {
            reg.nodes.remove(&id);
        }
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
