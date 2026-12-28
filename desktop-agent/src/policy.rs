//! Granular Computer Control permission policy with one-click Always Allow Full Control.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    FilesReadWrite,
    FilesDeleteMove,
    ExternalApps,
    MouseKeyboard,
    ScreenCapture,
    ShellCommands,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyDecision {
    Allowed,
    AskRequired,
    Denied,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ComputerControlPolicy {
    /// Master one-click switch: when true, every capability is allowed without prompting.
    pub always_allow_all: bool,
    pub files_read_write: PermissionLevel,
    pub files_delete_move: PermissionLevel,
    pub external_apps: PermissionLevel,
    pub mouse_keyboard: PermissionLevel,
    pub screen_capture: PermissionLevel,
    pub shell_commands: PermissionLevel,
    /// Keep frameless draggable floating avatar on screen when main desktop window is closed.
    pub keep_floating_avatar_on_close: bool,
    /// Last persisted floating avatar screen coordinates.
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

impl ComputerControlPolicy {
    pub fn level_for(&self, cap: Capability) -> PermissionLevel {
        if self.always_allow_all {
            return PermissionLevel::Allow;
        }
        match cap {
            Capability::FilesReadWrite => self.files_read_write,
            Capability::FilesDeleteMove => self.files_delete_move,
            Capability::ExternalApps => self.external_apps,
            Capability::MouseKeyboard => self.mouse_keyboard,
            Capability::ScreenCapture => self.screen_capture,
            Capability::ShellCommands => self.shell_commands,
        }
    }

    pub fn evaluate(&self, cap: Capability) -> PolicyDecision {
        match self.level_for(cap) {
            PermissionLevel::Allow => PolicyDecision::Allowed,
            PermissionLevel::Ask => PolicyDecision::AskRequired,
            PermissionLevel::Deny => PolicyDecision::Denied,
        }
    }

    pub fn default_path() -> PathBuf {
        if let Ok(custom) = std::env::var("ZEV_DESKTOP_POLICY_PATH") {
            if !custom.trim().is_empty() {
                return PathBuf::from(custom);
            }
        }
        #[cfg(target_os = "windows")]
        {
            if let Ok(appdata) = std::env::var("APPDATA") {
                return PathBuf::from(appdata).join("ZevBot").join("desktop-policy.json");
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            #[cfg(target_os = "macos")]
            {
                return PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("ZevBot")
                    .join("desktop-policy.json");
            }
            #[cfg(not(target_os = "macos"))]
            {
                return PathBuf::from(home)
                    .join(".config")
                    .join("zevbot")
                    .join("desktop-policy.json");
            }
        }
        PathBuf::from("zev-desktop-policy.json")
    }

    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        std::fs::write(path, json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_policy_asks_for_all_and_keeps_avatar() {
        let p = ComputerControlPolicy::default();
        assert!(!p.always_allow_all);
        assert!(p.keep_floating_avatar_on_close);
        for cap in [
            Capability::FilesReadWrite,
            Capability::FilesDeleteMove,
            Capability::ExternalApps,
            Capability::MouseKeyboard,
            Capability::ScreenCapture,
            Capability::ShellCommands,
        ] {
            assert_eq!(p.evaluate(cap), PolicyDecision::AskRequired);
        }
    }

    #[test]
    fn always_allow_all_overrides_granular_denies() {
        let p = ComputerControlPolicy {
            always_allow_all: true,
            files_delete_move: PermissionLevel::Deny,
            shell_commands: PermissionLevel::Deny,
            mouse_keyboard: PermissionLevel::Ask,
            ..Default::default()
        };
        assert_eq!(p.evaluate(Capability::FilesDeleteMove), PolicyDecision::Allowed);
        assert_eq!(p.evaluate(Capability::ShellCommands), PolicyDecision::Allowed);
        assert_eq!(p.evaluate(Capability::MouseKeyboard), PolicyDecision::Allowed);
    }

    #[test]
    fn granular_policy_enforces_allow_ask_deny() {
        let p = ComputerControlPolicy {
            always_allow_all: false,
            files_read_write: PermissionLevel::Allow,
            files_delete_move: PermissionLevel::Deny,
            external_apps: PermissionLevel::Allow,
            mouse_keyboard: PermissionLevel::Ask,
            screen_capture: PermissionLevel::Allow,
            shell_commands: PermissionLevel::Deny,
            ..Default::default()
        };
        assert_eq!(p.evaluate(Capability::FilesReadWrite), PolicyDecision::Allowed);
        assert_eq!(p.evaluate(Capability::FilesDeleteMove), PolicyDecision::Denied);
        assert_eq!(p.evaluate(Capability::ExternalApps), PolicyDecision::Allowed);
        assert_eq!(p.evaluate(Capability::MouseKeyboard), PolicyDecision::AskRequired);
        assert_eq!(p.evaluate(Capability::ScreenCapture), PolicyDecision::Allowed);
        assert_eq!(p.evaluate(Capability::ShellCommands), PolicyDecision::Denied);
    }

    #[test]
    fn policy_roundtrips_on_disk() {
        let dir = std::env::temp_dir().join(format!("zev-policy-test-{}", std::process::id()));
        let path = dir.join("policy.json");
        let orig = ComputerControlPolicy {
            always_allow_all: false,
            files_read_write: PermissionLevel::Allow,
            files_delete_move: PermissionLevel::Deny,
            external_apps: PermissionLevel::Allow,
            mouse_keyboard: PermissionLevel::Allow,
            screen_capture: PermissionLevel::Ask,
            shell_commands: PermissionLevel::Deny,
            keep_floating_avatar_on_close: true,
            avatar_x: Some(1240.5),
            avatar_y: Some(680.0),
        };
        orig.save(&path).expect("save policy");
        let loaded = ComputerControlPolicy::load(&path);
        assert_eq!(orig, loaded);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
