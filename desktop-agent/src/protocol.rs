//! Typed wire protocol between zev-desktop-agent and botd's computer_bridge.

use crate::policy::{Capability, ComputerControlPolicy};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum DesktopAction {
    FileRead {
        path: String,
        #[serde(default)]
        max_bytes: Option<usize>,
    },
    FileWrite {
        path: String,
        content: String,
        #[serde(default)]
        append: bool,
    },
    FileDelete {
        path: String,
        #[serde(default)]
        recursive: bool,
    },
    FileMove {
        from: String,
        to: String,
    },
    FileList {
        path: String,
    },
    FileSearch {
        path: String,
        query: String,
        #[serde(default)]
        max_results: Option<usize>,
    },
    AppOpen {
        app: String,
        #[serde(default)]
        args: Vec<String>,
    },
    AppFocus {
        app: String,
    },
    AppQuit {
        app: String,
    },
    AppListRunning,
    ScreenCapture {
        #[serde(default)]
        display: Option<u32>,
    },
    DisplayInfo,
    MouseMove {
        x: i32,
        y: i32,
    },
    MouseClick {
        x: Option<i32>,
        y: Option<i32>,
        #[serde(default)]
        button: Option<String>,
        #[serde(default)]
        double: bool,
    },
    MouseDrag {
        from_x: i32,
        from_y: i32,
        to_x: i32,
        to_y: i32,
    },
    MouseScroll {
        #[serde(default)]
        dx: i32,
        #[serde(default)]
        dy: i32,
    },
    KeyboardType {
        text: String,
    },
    KeyboardHotkey {
        keys: Vec<String>,
    },
    ShellExec {
        command: String,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        timeout_secs: Option<u64>,
    },
    CheckOsPermissions,
}

impl DesktopAction {
    pub fn required_capability(&self) -> Option<Capability> {
        match self {
            Self::FileRead { .. }
            | Self::FileWrite { .. }
            | Self::FileList { .. }
            | Self::FileSearch { .. } => Some(Capability::FilesReadWrite),
            Self::FileDelete { .. } | Self::FileMove { .. } => Some(Capability::FilesDeleteMove),
            Self::AppOpen { .. }
            | Self::AppFocus { .. }
            | Self::AppQuit { .. }
            | Self::AppListRunning => Some(Capability::ExternalApps),
            Self::ScreenCapture { .. } | Self::DisplayInfo => Some(Capability::ScreenCapture),
            Self::MouseMove { .. }
            | Self::MouseClick { .. }
            | Self::MouseDrag { .. }
            | Self::MouseScroll { .. }
            | Self::KeyboardType { .. }
            | Self::KeyboardHotkey { .. } => Some(Capability::MouseKeyboard),
            Self::ShellExec { .. } => Some(Capability::ShellCommands),
            Self::CheckOsPermissions => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NodeInfo {
    pub node_id: String,
    pub hostname: String,
    pub os: String,
    pub arch: String,
    pub version: String,
    pub policy: ComputerControlPolicy,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentToServer {
    Register(NodeInfo),
    PolicyUpdated {
        policy: ComputerControlPolicy,
    },
    ActionResult {
        request_id: String,
        ok: bool,
        #[serde(default)]
        code: Option<String>,
        #[serde(default)]
        error: Option<String>,
        #[serde(default)]
        data: Value,
    },
    Pong {
        ts: i64,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerToAgent {
    Registered {
        node_id: String,
    },
    Execute {
        request_id: String,
        action: DesktopAction,
        #[serde(default)]
        approved_by_user: bool,
    },
    SyncPolicy {
        policy: ComputerControlPolicy,
    },
    Ping {
        ts: i64,
    },
}
