//! The screens the bots work on. A desk is a virtual display with a window manager, a message bus
//! through which programs can be read, and a stream the web app shows. A desk is set up when a bot
//! first needs it and cleared away when it stands idle. Without Xvfb and Openbox there are none.
//! It is a place to work, not a wall: all bots are the same system user.

use std::collections::HashMap;
use std::io::{Error, Result};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

/// The stream of display N listens on this port plus N.
const STREAM_PORTS: u16 = 6800;

/// How to reach a desk.
#[derive(Clone)]
pub struct Info {
    /// Its display, such as ":101".
    pub display: String,
    /// The address of its message bus.
    pub bus: String,
    pub port: u16,
    /// The password of its stream.
    pub token: String,
}

/// One running desk. Its programs end with it.
struct Desk {
    number: u16,
    info: Info,
    programs: Vec<Child>,
    last_used: Instant,
}

impl Desk {
    fn works(&mut self) -> bool {
        self.programs.iter_mut().all(|program| program.try_wait().is_ok_and(|ended| ended.is_none()))
    }

    /// Starts a program on this desk; it lives as long as the desk does.
    fn start(&mut self, program: &str, setup: impl FnOnce(&mut Command, &Info)) -> Result<()> {
        let mut command = Command::new(program);
        command.env("DISPLAY", &self.info.display).env("DBUS_SESSION_BUS_ADDRESS", &self.info.bus);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
        setup(&mut command, &self.info);
        self.programs.push(command.spawn()?);
        Ok(())
    }
}

pub struct Screens {
    /// How many desks may stand at once, and the display number before the first of them.
    limit: u16,
    first: u16,
    idle: Duration,
    size: String,
    run_dir: PathBuf,
    /// The desks by bot.
    desks: Mutex<HashMap<String, Desk>>,
}

impl Screens {
    /// None when the owner switched screens off or this machine lacks the programs.
    pub fn from_env(run_dir: PathBuf) -> Option<Screens> {
        let wanted = crate::env("SCREENS", "on") != "off";
        if !(wanted && ["Xvfb", "openbox"].into_iter().all(on_path)) {
            return None;
        }
        std::fs::create_dir_all(&run_dir).ok()?;
        let number = |key: &str, usual: u16| crate::env(key, "").parse().unwrap_or(usual);
        Some(Screens {
            limit: number("MAX_SCREENS", 3).clamp(1, 50),
            first: number("SCREEN_BASE", 100).clamp(1, 1000),
            idle: Duration::from_secs(u64::from(number("SCREEN_IDLE_MINUTES", 10)) * 60),
            size: crate::env("SCREEN_SIZE", "1280x800"),
            run_dir,
            desks: Mutex::default(),
        })
    }

    /// The size of every desk, such as "1280x800" (SCREEN_SIZE).
    pub fn size(&self) -> &str {
        &self.size
    }

    pub async fn is_live(&self, bot_id: &str) -> bool {
        self.desks.lock().await.contains_key(bot_id)
    }

    /// The bot's desk, set up if it has none. With all desks taken, the one that was left alone
    /// longest makes room, unless its bot is at work; if all of them are, there is none to give.
    pub async fn ensure(&self, bot_id: &str, busy: impl Fn(&str) -> bool) -> Option<Info> {
        let mut desks = self.desks.lock().await;
        if let Some(desk) = desks.get_mut(bot_id)
            && desk.works()
        {
            desk.last_used = Instant::now();
            return Some(desk.info.clone());
        }
        // A program of it died: clear the desk and set it up anew.
        self.clear(&mut desks, bot_id).await;
        if desks.len() >= usize::from(self.limit) {
            let free = desks.iter().filter(|(bot, _)| !busy(bot));
            let (longest, _) = free.min_by_key(|(_, desk)| desk.last_used)?;
            let longest = longest.clone();
            self.clear(&mut desks, &longest).await;
        }
        let mut numbers = self.first + 1..=self.first + self.limit;
        let number = numbers.find(|n| !desks.values().any(|desk| desk.number == *n))?;
        match self.set_up(number).await {
            Ok(desk) => {
                let info = desk.info.clone();
                desks.insert(bot_id.to_owned(), desk);
                Some(info)
            }
            Err(problem) => {
                eprintln!("display {number} could not be set up: {problem}");
                None
            }
        }
    }

    async fn set_up(&self, number: u16) -> Result<Desk> {
        let bus_file = self.run_dir.join(format!("bus-{number}"));
        let mut desk = Desk {
            number,
            info: Info {
                display: format!(":{number}"),
                bus: format!("unix:path={}", bus_file.display()),
                port: STREAM_PORTS + number,
                token: crate::random_bytes(16).iter().map(|byte| format!("{byte:02x}")).collect(),
            },
            programs: Vec::new(),
            last_used: Instant::now(),
        };

        // What a crash left behind would keep the new programs from starting.
        let display_file = PathBuf::from(format!("/tmp/.X11-unix/X{number}"));
        for left in [&PathBuf::from(format!("/tmp/.X{number}-lock")), &display_file, &bus_file] {
            let _ = std::fs::remove_file(left);
        }

        desk.start("Xvfb", |xvfb, desk| {
            xvfb.arg(&desk.display).args(["-screen", "0"]).arg(format!("{}x24", self.size)).args(["-nolisten", "tcp"]);
        })?;
        let ready = async {
            while !display_file.exists() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), ready).await.map_err(|_| Error::other("Xvfb did not get ready"))?;
        desk.start("dbus-daemon", |bus, desk| {
            bus.args(["--session", "--nofork"]).arg(format!("--address={}", desk.bus));
        })?;
        desk.start("openbox", |_, _| {})?;
        if on_path("voxl") {
            // Only this machine reaches the stream, and only with the token; HTTPS is the proxy's work.
            desk.start("voxl", |stream, desk| {
                stream.args(["--addr", "127.0.0.1", "--port"]).arg(desk.port.to_string());
                stream.args(["--allowed-hosts", "*", "--audio-enabled", "false"]);
                stream.args(["--file-transfers", "none", "--enable-clipboard", "true"]);
                stream.env("VOXL_PASSWORD", &desk.token);
            })?;
            // The web app opens the stream at once; before it listens the proxy answers 502.
            if !listens(desk.info.port, Duration::from_secs(6)).await {
                return Err(Error::other("voxl did not get ready"));
            }
        }
        Ok(desk)
    }

    /// Clears the desks nobody has used for a while.
    pub async fn reap(&self, busy: impl Fn(&str) -> bool) {
        let mut desks = self.desks.lock().await;
        let left_alone = |(bot, desk): &(&String, &Desk)| desk.last_used.elapsed() > self.idle && !busy(bot);
        let bots: Vec<String> = desks.iter().filter(left_alone).map(|(bot, _)| bot.clone()).collect();
        for bot in bots {
            self.clear(&mut desks, &bot).await;
        }
    }

    pub async fn remove(&self, bot_id: &str) {
        // Closing a browser takes seconds; the other bots need not wait for it.
        let mut own = HashMap::new();
        if let Some(desk) = self.desks.lock().await.remove(bot_id) {
            own.insert(bot_id.to_owned(), desk);
        }
        self.clear(&mut own, bot_id).await;
    }

    /// Takes a desk away. Its browser is closed first, so that it saves what it is signed in to.
    async fn clear(&self, desks: &mut HashMap<String, Desk>, bot_id: &str) {
        let Some(desk) = desks.remove(bot_id) else { return };
        if on_path("agent-browser") {
            let data = self.run_dir.parent().unwrap_or(&self.run_dir);
            let mut close = Command::new("agent-browser");
            close.args(["--session", &browser_session(bot_id), "close"]).stdin(Stdio::null());
            close.env("AGENT_BROWSER_SOCKET_DIR", browser_socket_dir(data)).env("XDG_RUNTIME_DIR", data.join("browser-runtime"));
            let _ = tokio::time::timeout(Duration::from_secs(10), close.output()).await;
        }
        drop(desk);
    }
}

/// Whether something on this machine takes connections on the port within the time.
async fn listens(port: u16, within: Duration) -> bool {
    let up = async {
        while tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_err() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(within, up).await.is_ok()
}

pub fn on_path(program: &str) -> bool {
    let folders = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&folders).any(|folder| folder.join(program).is_file())
}

/// The name agent-browser knows a bot's browser by.
pub fn browser_session(bot_id: &str) -> String {
    ["bot", bot_id].join("-")
}

/// A short private socket path avoids Unix socket length limits for long data paths.
pub fn browser_socket_dir(data: &Path) -> PathBuf {
    use sha2::{Digest, Sha256};
    let id = format!("{:x}", Sha256::digest(data.as_os_str().as_encoded_bytes()));
    std::env::temp_dir().join(format!("zev-browser-{}", &id[..16]))
}

/// Launch flags every Bot browser gets after `base`: Chrome must not announce automation
/// (navigator.webdriver, the "controlled by automated software" bar), or Google refuses sign-in
/// with "This browser or app may not be secure".
pub fn browser_args(base: &str) -> String {
    format!("{base},--disable-blink-features=AutomationControlled,--disable-infobars,--no-default-browser-check,--disable-session-crashed-bubble,--hide-crash-restore-bubble,--no-first-run")
}

/// Sanitizes a Chromium profile's Preferences JSON so unclean exits (e.g. service restarts)
/// never trigger the "Restore pages? Chrome didn't shut down correctly" popup over recordings.
pub fn sanitize_chrome_profile(profile_dir: &Path) {
    for pref in [
        profile_dir.join("Default").join("Preferences"),
        profile_dir.join("Preferences"),
    ] {
        let Ok(raw) = std::fs::read_to_string(&pref) else {
            continue;
        };
        let Ok(mut val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        let mut changed = false;
        if let Some(root) = val.as_object_mut() {
            if let Some(v) = root.get_mut("exited_cleanly") {
                if *v != serde_json::Value::Bool(true) {
                    *v = serde_json::Value::Bool(true);
                    changed = true;
                }
            }
            let prof = root
                .entry("profile")
                .or_insert_with(|| serde_json::json!({}));
            if let Some(pobj) = prof.as_object_mut() {
                if pobj.get("exit_type").and_then(|v| v.as_str()) != Some("Normal") {
                    pobj.insert("exit_type".into(), serde_json::Value::String("Normal".into()));
                    changed = true;
                }
                if pobj.get("exited_cleanly").and_then(|v| v.as_bool()) != Some(true) {
                    pobj.insert("exited_cleanly".into(), serde_json::Value::Bool(true));
                    changed = true;
                }
            }
        }
        if changed {
            if let Ok(serialized) = serde_json::to_string(&val) {
                let tmp = pref.with_extension("tmp");
                if std::fs::write(&tmp, serialized).is_ok() {
                    let _ = std::fs::rename(&tmp, &pref);
                }
            }
        }
    }
}

/// The browser Bots drive: the real Google Chrome when it is installed (Google refuses to sign
/// in to "Chrome for Testing", which agent-browser downloads), else agent-browser's own Chrome.
/// ZEV_BROWSER_EXECUTABLE overrides; set it to "bundled" to force agent-browser's Chrome.
pub fn browser_executable() -> Option<String> {
    let chosen = std::env::var("ZEV_BROWSER_EXECUTABLE").unwrap_or_default();
    if chosen == "bundled" {
        return None;
    }
    if !chosen.is_empty() {
        return Path::new(&chosen).is_file().then_some(chosen);
    }
    ["/opt/google/chrome/chrome", "/usr/bin/google-chrome-stable"]
        .into_iter()
        .find(|p| Path::new(p).is_file())
        .map(String::from)
}

/// What a harness needs so that its programs open on this desk, in the bot's own browser profile.
pub fn bot_env(info: &Info, bot_id: &str, bot_dir: &Path) -> HashMap<String, String> {
    bot_env_with_profile(info, bot_id, &bot_dir.join("browser"))
}

/// The same with a browser profile of the caller's choice.
pub fn bot_env_with_profile(info: &Info, bot_id: &str, profile: &Path) -> HashMap<String, String> {
    sanitize_chrome_profile(profile);
    let on = || "1".to_owned();
    let settings = [
        ("DISPLAY", info.display.clone()),
        ("DBUS_SESSION_BUS_ADDRESS", info.bus.clone()),
        // Qt and GTK programs let themselves be read only when asked to.
        ("ACCESSIBILITY_ENABLED", on()),
        ("QT_ACCESSIBILITY", on()),
        ("AGENT_BROWSER_SESSION", browser_session(bot_id)),
        ("AGENT_BROWSER_PROFILE", profile.to_string_lossy().into_owned()),
        ("AGENT_BROWSER_ARGS", browser_args("--start-maximized")),
        ("AGENT_BROWSER_HEADED", on()),
        ("AGENT_BROWSER_NO_XVFB", on()),
    ];
    let chrome = browser_executable().map(|path| ("AGENT_BROWSER_EXECUTABLE_PATH", path));
    settings.into_iter().chain(chrome).map(|(key, value)| (key.to_owned(), value)).collect()
}

#[cfg(test)]
mod browser_launch_tests {
    use super::*;
    #[tokio::test]
    async fn a_stream_is_ready_only_once_it_listens() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(listens(port, Duration::from_secs(1)).await);
        drop(listener);
        assert!(!listens(port, Duration::from_millis(250)).await);
    }

    #[test]
    fn bot_browser_hides_automation() {
        let args = browser_args("--start-maximized");
        assert!(args.starts_with("--start-maximized,"));
        assert!(args.contains("--disable-blink-features=AutomationControlled"));
        assert!(!args.contains("--enable-automation"));
        assert!(args.contains("--disable-session-crashed-bubble"));
        assert!(args.contains("--hide-crash-restore-bubble"));
        assert!(args.contains("--no-first-run"));
    }

    #[test]
    fn sanitizes_crashed_chrome_preferences_without_losing_settings() {
        let dir = std::env::temp_dir().join(format!("zev-chrome-pref-{}", crate::short_id()));
        let def = dir.join("Default");
        std::fs::create_dir_all(&def).unwrap();
        let pref = def.join("Preferences");
        std::fs::write(
            &pref,
            r#"{"exited_cleanly":false,"profile":{"exit_type":"Crashed","exited_cleanly":false,"name":"Bot"},"custom":42}"#,
        )
        .unwrap();
        sanitize_chrome_profile(&dir);
        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&pref).unwrap()).unwrap();
        assert_eq!(parsed["exited_cleanly"], true);
        assert_eq!(parsed["profile"]["exit_type"], "Normal");
        assert_eq!(parsed["profile"]["exited_cleanly"], true);
        assert_eq!(parsed["profile"]["name"], "Bot");
        assert_eq!(parsed["custom"], 42);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
