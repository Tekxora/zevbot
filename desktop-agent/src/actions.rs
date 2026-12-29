//! Cross-platform OS-level computer-control action executor gated by ComputerControlPolicy.

#[cfg(target_os = "macos")]
use crate::mac;
use crate::policy::{ComputerControlPolicy, PolicyDecision};
use crate::protocol::DesktopAction;
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use tokio::process::Command;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActionOutcome {
    pub ok: bool,
    pub code: Option<String>,
    pub error: Option<String>,
    pub data: Value,
}

impl ActionOutcome {
    pub fn ok(data: Value) -> Self {
        Self { ok: true, code: None, error: None, data }
    }

    pub fn err(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            code: Some(code.into()),
            error: Some(message.into()),
            data: Value::Null,
        }
    }
}

/// Evaluate policy and execute the requested desktop action.
pub async fn execute_action(
    policy: &ComputerControlPolicy,
    action: &DesktopAction,
    approved_by_user: bool,
) -> ActionOutcome {
    if let Some(cap) = action.required_capability() {
        match policy.evaluate(cap) {
            PolicyDecision::Allowed => {}
            PolicyDecision::AskRequired if approved_by_user => {}
            PolicyDecision::AskRequired => {
                return ActionOutcome::err(
                    "approval_required",
                    format!(
                        "Permission required for {:?}. Enable Always Allow in ZevBot Desktop Settings -> Computer Control or approve this action.",
                        cap
                    ),
                );
            }
            PolicyDecision::Denied => {
                return ActionOutcome::err(
                    "permission_denied",
                    format!(
                        "Action blocked by Computer Control policy ({:?} is set to Always Deny).",
                        cap
                    ),
                );
            }
        }
    }

    match action {
        DesktopAction::FileRead { path, max_bytes } => file_read(path, *max_bytes).await,
        DesktopAction::FileWrite { path, content, append } => file_write(path, content, *append).await,
        DesktopAction::FileDelete { path, recursive } => file_delete(path, *recursive).await,
        DesktopAction::FileMove { from, to } => file_move(from, to).await,
        DesktopAction::FileList { path } => file_list(path).await,
        DesktopAction::FileSearch { path, query, max_results } => {
            file_search(path, query, max_results.unwrap_or(50)).await
        }
        DesktopAction::AppOpen { app, args } => app_open(app, args).await,
        DesktopAction::AppFocus { app } => app_focus(app).await,
        DesktopAction::AppQuit { app } => app_quit(app).await,
        DesktopAction::AppListRunning => app_list_running().await,
        DesktopAction::ScreenCapture { display } => screen_capture(*display).await,
        DesktopAction::DisplayInfo => display_info().await,
        DesktopAction::MouseMove { x, y } => mouse_move(*x, *y).await,
        DesktopAction::MouseClick { x, y, button, double } => {
            mouse_click(*x, *y, button.as_deref().unwrap_or("left"), *double).await
        }
        DesktopAction::MouseDrag { from_x, from_y, to_x, to_y } => {
            mouse_drag(*from_x, *from_y, *to_x, *to_y).await
        }
        DesktopAction::MouseScroll { dx, dy } => mouse_scroll(*dx, *dy).await,
        DesktopAction::KeyboardType { text } => keyboard_type(text).await,
        DesktopAction::KeyboardHotkey { keys } => keyboard_hotkey(keys).await,
        DesktopAction::ShellExec { command, cwd, timeout_secs } => {
            shell_exec(command, cwd.as_deref(), timeout_secs.unwrap_or(60)).await
        }
        DesktopAction::CheckOsPermissions => check_os_permissions().await,
    }
}

async fn file_read(path: &str, max_bytes: Option<usize>) -> ActionOutcome {
    let limit = max_bytes.unwrap_or(512 * 1024).min(8 * 1024 * 1024);
    match tokio::fs::read(path).await {
        Ok(bytes) => {
            let truncated = bytes.len() > limit;
            let slice = if truncated { &bytes[..limit] } else { &bytes[..] };
            match std::str::from_utf8(slice) {
                Ok(text) => ActionOutcome::ok(json!({
                    "path": path,
                    "encoding": "utf8",
                    "content": text,
                    "bytes": bytes.len(),
                    "truncated": truncated,
                })),
                Err(_) => ActionOutcome::ok(json!({
                    "path": path,
                    "encoding": "base64",
                    "content": B64.encode(slice),
                    "bytes": bytes.len(),
                    "truncated": truncated,
                })),
            }
        }
        Err(e) => ActionOutcome::err("io_error", format!("Failed to read {path}: {e}")),
    }
}

async fn file_write(path: &str, content: &str, append: bool) -> ActionOutcome {
    if let Some(parent) = Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            if let Err(e) = tokio::fs::create_dir_all(parent).await {
                return ActionOutcome::err("io_error", format!("Failed to create parent dir: {e}"));
            }
        }
    }
    let res = if append {
        use tokio::io::AsyncWriteExt;
        match tokio::fs::OpenOptions::new().create(true).append(true).open(path).await {
            Ok(mut f) => f.write_all(content.as_bytes()).await,
            Err(e) => Err(e),
        }
    } else {
        tokio::fs::write(path, content.as_bytes()).await
    };
    match res {
        Ok(()) => ActionOutcome::ok(json!({ "path": path, "bytes": content.len(), "append": append })),
        Err(e) => ActionOutcome::err("io_error", format!("Failed to write {path}: {e}")),
    }
}

async fn file_delete(path: &str, recursive: bool) -> ActionOutcome {
    let meta = match tokio::fs::metadata(path).await {
        Ok(m) => m,
        Err(e) => return ActionOutcome::err("io_error", format!("Cannot stat {path}: {e}")),
    };
    let res = if meta.is_dir() {
        if recursive {
            tokio::fs::remove_dir_all(path).await
        } else {
            tokio::fs::remove_dir(path).await
        }
    } else {
        tokio::fs::remove_file(path).await
    };
    match res {
        Ok(()) => ActionOutcome::ok(json!({ "deleted": path, "recursive": recursive })),
        Err(e) => ActionOutcome::err("io_error", format!("Failed to delete {path}: {e}")),
    }
}

async fn file_move(from: &str, to: &str) -> ActionOutcome {
    if let Some(parent) = Path::new(to).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
    }
    match tokio::fs::rename(from, to).await {
        Ok(()) => ActionOutcome::ok(json!({ "from": from, "to": to })),
        Err(e) => ActionOutcome::err("io_error", format!("Failed to move {from} -> {to}: {e}")),
    }
}

async fn file_list(path: &str) -> ActionOutcome {
    let mut rd = match tokio::fs::read_dir(path).await {
        Ok(r) => r,
        Err(e) => return ActionOutcome::err("io_error", format!("Failed to list {path}: {e}")),
    };
    let mut entries = Vec::new();
    while let Ok(Some(entry)) = rd.next_entry().await {
        let name = entry.file_name().to_string_lossy().to_string();
        let meta = entry.metadata().await.ok();
        entries.push(json!({
            "name": name,
            "path": entry.path().to_string_lossy(),
            "is_dir": meta.as_ref().map(|m| m.is_dir()).unwrap_or(false),
            "bytes": meta.as_ref().map(|m| m.len()).unwrap_or(0),
        }));
    }
    ActionOutcome::ok(json!({ "path": path, "entries": entries }))
}

async fn file_search(root: &str, query: &str, max_results: usize) -> ActionOutcome {
    let needle = query.to_lowercase();
    let cap = max_results.clamp(1, 200);
    let root_owned = root.to_string();
    let res = tokio::task::spawn_blocking(move || {
        let mut stack = vec![std::path::PathBuf::from(&root_owned)];
        let mut hits = Vec::new();
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for entry in rd.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if name.to_lowercase().contains(&needle) {
                    hits.push(path.to_string_lossy().to_string());
                    if hits.len() >= cap {
                        return hits;
                    }
                }
                if entry.file_type().map(|t| t.is_dir()).unwrap_or(false)
                    && !name.starts_with('.')
                    && name != "node_modules"
                    && name != "target"
                {
                    stack.push(path);
                }
            }
        }
        hits
    })
    .await;

    match res {
        Ok(matches) => ActionOutcome::ok(json!({ "root": root, "query": query, "matches": matches })),
        Err(e) => ActionOutcome::err("search_error", format!("Search task failed: {e}")),
    }
}

async fn run_cmd(program: &str, args: &[&str], timeout_secs: u64) -> Result<(i32, String, String), String> {
    let fut = Command::new(program).args(args).output();
    let out = tokio::time::timeout(Duration::from_secs(timeout_secs.clamp(1, 600)), fut)
        .await
        .map_err(|_| format!("Command timed out after {timeout_secs}s"))?
        .map_err(|e| format!("Failed to spawn {program}: {e}"))?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    ))
}

async fn app_open(app: &str, args: &[String]) -> ActionOutcome {
    #[cfg(target_os = "macos")]
    {
        // Links and files go to the app to open; anything else is a command-line option for it.
        let (open, options): (Vec<&String>, Vec<&String>) =
            args.iter().partition(|a| !a.starts_with('-') && (a.contains("://") || Path::new(a).exists()));
        let mut cmd = Command::new("open");
        if app.contains("://") || app.starts_with('/') && !app.ends_with(".app") {
            cmd.arg(app);
        } else {
            cmd.arg("-a").arg(app);
        }
        cmd.args(open);
        if !options.is_empty() {
            cmd.arg("--args").args(options);
        }
        return match cmd.output().await {
            Ok(o) if o.status.success() => ActionOutcome::ok(json!({ "opened": app })),
            Ok(o) => ActionOutcome::err("app_error", String::from_utf8_lossy(&o.stderr).trim()),
            Err(e) => ActionOutcome::err("app_error", format!("open failed: {e}")),
        };
    }
    #[cfg(target_os = "windows")]
    {
        let arg_part = if args.is_empty() {
            String::new()
        } else {
            let escaped: Vec<String> = args.iter().map(|a| format!("'{}'", a.replace('\'', "''"))).collect();
            format!(" -ArgumentList {}", escaped.join(","))
        };
        let ps = format!("Start-Process '{}'{}", app.replace('\'', "''"), arg_part);
        return match run_cmd("powershell.exe", &["-NoProfile", "-Command", &ps], 20).await {
            Ok((0, _, _)) => ActionOutcome::ok(json!({ "opened": app })),
            Ok((_, _, err)) => ActionOutcome::err("app_error", err.trim()),
            Err(e) => ActionOutcome::err("app_error", e),
        };
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let mut cmd = Command::new(app);
        cmd.args(args);
        match cmd.spawn() {
            Ok(_) => ActionOutcome::ok(json!({ "opened": app })),
            Err(_) => match run_cmd("xdg-open", &[app], 15).await {
                Ok((0, _, _)) => ActionOutcome::ok(json!({ "opened": app })),
                Ok((_, _, err)) => ActionOutcome::err("app_error", err.trim()),
                Err(e) => ActionOutcome::err("app_error", e),
            },
        }
    }
}

async fn app_focus(app: &str) -> ActionOutcome {
    #[cfg(target_os = "macos")]
    {
        return match run_cmd("open", &["-a", app], 10).await {
            Ok((0, _, _)) => ActionOutcome::ok(json!({ "focused": app })),
            Ok((_, _, err)) => ActionOutcome::err("app_error", err.trim()),
            Err(e) => ActionOutcome::err("app_error", e),
        };
    }
    #[cfg(target_os = "windows")]
    {
        let ps = format!(
            "$wshell = New-Object -ComObject wscript.shell; $ok = $wshell.AppActivate('{}'); if (-not $ok) {{ exit 1 }}",
            app.replace('\'', "''")
        );
        return match run_cmd("powershell.exe", &["-NoProfile", "-Command", &ps], 10).await {
            Ok((0, _, _)) => ActionOutcome::ok(json!({ "focused": app })),
            Ok((_, _, err)) => ActionOutcome::err("app_error", err.trim()),
            Err(e) => ActionOutcome::err("app_error", e),
        };
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        match run_cmd("wmctrl", &["-a", app], 10).await {
            Ok((0, _, _)) => ActionOutcome::ok(json!({ "focused": app })),
            Ok((_, _, err)) => ActionOutcome::err("app_error", err.trim()),
            Err(e) => ActionOutcome::err("app_error", e),
        }
    }
}

async fn app_quit(app: &str) -> ActionOutcome {
    #[cfg(target_os = "macos")]
    {
        let escaped = app.replace('\\', "\\\\").replace('"', "\\\"").replace(['\r', '\n'], " ");
        let script = format!("tell application \"{escaped}\" to quit");
        return match run_cmd("osascript", &["-e", &script], 10).await {
            Ok((0, _, _)) => ActionOutcome::ok(json!({ "quit": app })),
            Ok((_, _, err)) => ActionOutcome::err("app_error", err.trim()),
            Err(e) => ActionOutcome::err("app_error", e),
        };
    }
    #[cfg(target_os = "windows")]
    {
        let ps = format!("Stop-Process -Name '{}' -ErrorAction Stop", app.replace('\'', "''"));
        return match run_cmd("powershell.exe", &["-NoProfile", "-Command", &ps], 10).await {
            Ok((0, _, _)) => ActionOutcome::ok(json!({ "quit": app })),
            Ok((_, _, err)) => ActionOutcome::err("app_error", err.trim()),
            Err(e) => ActionOutcome::err("app_error", e),
        };
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        match run_cmd("pkill", &["-f", "--", app], 10).await {
            Ok((0, _, _)) => ActionOutcome::ok(json!({ "quit": app })),
            Ok((_, _, err)) => ActionOutcome::err("app_error", err.trim()),
            Err(e) => ActionOutcome::err("app_error", e),
        }
    }
}

async fn app_list_running() -> ActionOutcome {
    #[cfg(target_os = "macos")]
    {
        let script = "tell application \"System Events\" to get name of every process whose background only is false";
        return match run_cmd("osascript", &["-e", script], 10).await {
            Ok((0, out, _)) => {
                let apps: Vec<String> = out.trim().split(", ").filter(|s| !s.is_empty()).map(str::to_string).collect();
                ActionOutcome::ok(json!({ "apps": apps }))
            }
            Ok((_, _, err)) => ActionOutcome::err("app_error", err.trim()),
            Err(e) => ActionOutcome::err("app_error", e),
        };
    }
    #[cfg(target_os = "windows")]
    {
        let ps = "Get-Process | Where-Object { $_.MainWindowTitle } | Select-Object -ExpandProperty ProcessName -Unique";
        return match run_cmd("powershell.exe", &["-NoProfile", "-Command", ps], 10).await {
            Ok((0, out, _)) => {
                let apps: Vec<String> = out.lines().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
                ActionOutcome::ok(json!({ "apps": apps }))
            }
            Ok((_, _, err)) => ActionOutcome::err("app_error", err.trim()),
            Err(e) => ActionOutcome::err("app_error", e),
        };
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        match run_cmd("ps", &["-eo", "comm="], 10).await {
            Ok((0, out, _)) => {
                let mut apps: Vec<String> = out.lines().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
                apps.sort();
                apps.dedup();
                ActionOutcome::ok(json!({ "apps": apps }))
            }
            Ok((_, _, err)) => ActionOutcome::err("app_error", err.trim()),
            Err(e) => ActionOutcome::err("app_error", e),
        }
    }
}

async fn screen_capture(display: Option<u32>) -> ActionOutcome {
    #[cfg(target_os = "macos")]
    return mac_screen(display.unwrap_or(1).max(1)).await;
    #[cfg(not(target_os = "macos"))]
    other_screen(display).await
}

/// A small JPEG whose pixels the mouse actions understand: a Retina screenshot is over 5 MB and
/// its pixels are not the points the mouse uses.
#[cfg(target_os = "macos")]
async fn mac_screen(display: u32) -> ActionOutcome {
    if !mac::can_see_screen() {
        return needs_grant("Screen Recording");
    }
    let screens = mac::displays();
    if screens.is_empty() {
        return ActionOutcome::err("capture_error", "The computer's screen is asleep. The owner has to wake it first.");
    }
    let Some(screen) = screens.get(display as usize - 1) else {
        return ActionOutcome::err("invalid_args", format!("There are {} screens", screens.len()));
    };
    let dir = std::env::temp_dir();
    let id = format!("zev-shot-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros());
    let (png, jpg) = (dir.join(format!("{id}.png")), dir.join(format!("{id}.jpg")));
    let (png_s, jpg_s) = (png.to_string_lossy().to_string(), jpg.to_string_lossy().to_string());
    let width = screen.width.min(1440.0).round();
    let made = async {
        let done = |r: Result<(i32, String, String), String>| match r {
            Ok((0, _, _)) => Ok(()),
            Ok((_, _, e)) => Err(e.trim().to_string()),
            Err(e) => Err(e),
        };
        done(run_cmd("/usr/sbin/screencapture", &["-x", "-C", "-D", &display.to_string(), "-t", "png", &png_s], 15).await)?;
        done(run_cmd("sips", &["-s", "format", "jpeg", "-s", "formatOptions", "75", "--resampleWidth", &width.to_string(), &png_s, "--out", &jpg_s], 15).await)?;
        tokio::fs::read(&jpg).await.map_err(|e| format!("Failed reading screenshot: {e}"))
    }
    .await;
    let _ = tokio::fs::remove_file(&png).await;
    let _ = tokio::fs::remove_file(&jpg).await;
    match made {
        Ok(bytes) => {
            mac::set_view(screen.origin, screen.width / width);
            ActionOutcome::ok(json!({
                "mime_type": "image/jpeg",
                "width": width as i64,
                "height": (screen.height * width / screen.width).round() as i64,
                "screens": screens.len(),
                "base64": B64.encode(bytes),
            }))
        }
        Err(e) => ActionOutcome::err("capture_error", e),
    }
}

#[cfg(target_os = "macos")]
fn needs_grant(name: &str) -> ActionOutcome {
    ActionOutcome::err(
        "needs_permission",
        format!("macOS has not allowed this yet. The owner turns on ZevBot under System Settings, Privacy & Security, {name}, then opens ZevBot again."),
    )
}

#[cfg(not(target_os = "macos"))]
async fn other_screen(display: Option<u32>) -> ActionOutcome {
    let tmp = std::env::temp_dir().join(format!("zev-shot-{}.png", chrono::Utc::now().timestamp_millis()));
    let tmp_str = tmp.to_string_lossy().to_string();

    #[cfg(target_os = "windows")]
    let cap_res = {
        let _ = display;
        let ps = format!(
            "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; \
             $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds; \
             $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height; \
             $g = [System.Drawing.Graphics]::FromImage($bmp); \
             $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size); \
             $bmp.Save('{}', [System.Drawing.Imaging.ImageFormat]::Png); \
             $g.Dispose(); $bmp.Dispose()",
            tmp_str.replace('\'', "''")
        );
        run_cmd("powershell.exe", &["-NoProfile", "-Command", &ps], 15).await
    };

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let cap_res = {
        let _ = display;
        match run_cmd("scrot", &[&tmp_str], 15).await {
            Ok((0, o, e)) => Ok((0, o, e)),
            _ => {
                let disp = std::env::var("DISPLAY").unwrap_or_else(|_| ":0".to_string());
                run_cmd("ffmpeg", &["-y", "-f", "x11grab", "-i", &disp, "-vframes", "1", &tmp_str], 15).await
            }
        }
    };

    match cap_res {
        Ok((0, _, _)) => match tokio::fs::read(&tmp).await {
            Ok(bytes) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                ActionOutcome::ok(json!({
                    "mime_type": "image/png",
                    "bytes": bytes.len(),
                    "base64": B64.encode(bytes),
                }))
            }
            Err(e) => ActionOutcome::err("capture_error", format!("Failed reading screenshot: {e}")),
        },
        Ok((_, _, err)) => ActionOutcome::err("capture_error", err.trim()),
        Err(e) => ActionOutcome::err("capture_error", e),
    }
}

async fn display_info() -> ActionOutcome {
    ActionOutcome::ok(json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
    }))
}

async fn mouse_move(x: i32, y: i32) -> ActionOutcome {
    #[cfg(target_os = "macos")]
    {
        if !mac::can_control() {
            return needs_grant("Accessibility");
        }
        mac::move_to(mac::from_picture(x, y));
        return ActionOutcome::ok(json!({ "x": x, "y": y }));
    }
    #[cfg(target_os = "windows")]
    {
        let ps = format!(
            "Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.Cursor]::Position = New-Object System.Drawing.Point({x}, {y})"
        );
        return match run_cmd("powershell.exe", &["-NoProfile", "-Command", &ps], 10).await {
            Ok((0, _, _)) => ActionOutcome::ok(json!({ "x": x, "y": y })),
            Ok((_, _, err)) => ActionOutcome::err("input_error", err.trim()),
            Err(e) => ActionOutcome::err("input_error", e),
        };
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        match run_cmd("xdotool", &["mousemove", &x.to_string(), &y.to_string()], 10).await {
            Ok((0, _, _)) => ActionOutcome::ok(json!({ "x": x, "y": y })),
            Ok((_, _, err)) => ActionOutcome::err("input_error", err.trim()),
            Err(e) => ActionOutcome::err("input_error", e),
        }
    }
}

async fn mouse_click(x: Option<i32>, y: Option<i32>, button: &str, double: bool) -> ActionOutcome {
    #[cfg(not(target_os = "macos"))]
    if let (Some(px), Some(py)) = (x, y) {
        let mv = mouse_move(px, py).await;
        if !mv.ok {
            return mv;
        }
    }
    #[cfg(target_os = "macos")]
    {
        if !mac::can_control() {
            return needs_grant("Accessibility");
        }
        let at = match (x, y) {
            (Some(x), Some(y)) => mac::from_picture(x, y),
            _ => mac::mouse_at(),
        };
        mac::click(at, button == "right", if double { 2 } else { 1 }).await;
        return ActionOutcome::ok(json!({ "clicked": true, "button": button, "double": double }));
    }
    #[cfg(target_os = "windows")]
    {
        let (down_flag, up_flag) = if button == "right" { (0x0008, 0x0010) } else { (0x0002, 0x0004) };
        let clicks = if double { 2 } else { 1 };
        let ps = format!(
            "$sig = '[DllImport(\"user32.dll\")] public static extern void mouse_event(int f, int dx, int dy, int d, int e);'; \
             $m = Add-Type -MemberDefinition $sig -Name WinMouse -Namespace Zev -PassThru; \
             for ($i = 0; $i -lt {clicks}; $i++) {{ $m::mouse_event({down_flag}, 0, 0, 0, 0); $m::mouse_event({up_flag}, 0, 0, 0, 0); }}"
        );
        return match run_cmd("powershell.exe", &["-NoProfile", "-Command", &ps], 10).await {
            Ok((0, _, _)) => ActionOutcome::ok(json!({ "clicked": true, "button": button, "double": double })),
            Ok((_, _, err)) => ActionOutcome::err("input_error", err.trim()),
            Err(e) => ActionOutcome::err("input_error", e),
        };
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let btn = if button == "right" { "3" } else { "1" };
        let args = if double { vec!["click", "--repeat", "2", btn] } else { vec!["click", btn] };
        match run_cmd("xdotool", &args, 10).await {
            Ok((0, _, _)) => ActionOutcome::ok(json!({ "clicked": true, "button": button, "double": double })),
            Ok((_, _, err)) => ActionOutcome::err("input_error", err.trim()),
            Err(e) => ActionOutcome::err("input_error", e),
        }
    }
}

async fn mouse_drag(from_x: i32, from_y: i32, to_x: i32, to_y: i32) -> ActionOutcome {
    #[cfg(target_os = "macos")]
    {
        if !mac::can_control() {
            return needs_grant("Accessibility");
        }
        mac::drag(mac::from_picture(from_x, from_y), mac::from_picture(to_x, to_y)).await;
        return ActionOutcome::ok(json!({ "from": [from_x, from_y], "to": [to_x, to_y] }));
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = mouse_move(from_x, from_y).await;
        let _ = mouse_move(to_x, to_y).await;
        ActionOutcome::ok(json!({ "from": [from_x, from_y], "to": [to_x, to_y] }))
    }
}

async fn mouse_scroll(dx: i32, dy: i32) -> ActionOutcome {
    #[cfg(target_os = "macos")]
    {
        if !mac::can_control() {
            return needs_grant("Accessibility");
        }
        mac::scroll(dx, dy);
        return ActionOutcome::ok(json!({ "dx": dx, "dy": dy }));
    }
    #[cfg(target_os = "windows")]
    {
        let delta = dy * 120;
        let ps = format!(
            "$sig = '[DllImport(\"user32.dll\")] public static extern void mouse_event(int f, int dx, int dy, int d, int e);'; \
             $m = Add-Type -MemberDefinition $sig -Name WinScroll -Namespace Zev -PassThru; \
             $m::mouse_event(0x0800, 0, 0, {delta}, 0)"
        );
        return match run_cmd("powershell.exe", &["-NoProfile", "-Command", &ps], 10).await {
            Ok((0, _, _)) => ActionOutcome::ok(json!({ "dx": dx, "dy": dy })),
            Ok((_, _, err)) => ActionOutcome::err("input_error", err.trim()),
            Err(e) => ActionOutcome::err("input_error", e),
        };
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let btn = if dy >= 0 { "4" } else { "5" };
        let count = dy.unsigned_abs().max(1).to_string();
        match run_cmd("xdotool", &["click", "--repeat", &count, btn], 10).await {
            Ok((0, _, _)) => ActionOutcome::ok(json!({ "dx": dx, "dy": dy })),
            Ok((_, _, err)) => ActionOutcome::err("input_error", err.trim()),
            Err(e) => ActionOutcome::err("input_error", e),
        }
    }
}

async fn keyboard_type(text: &str) -> ActionOutcome {
    #[cfg(target_os = "macos")]
    {
        if !mac::can_control() {
            return needs_grant("Accessibility");
        }
        mac::type_text(text).await;
        return ActionOutcome::ok(json!({ "typed": text.chars().count() }));
    }
    #[cfg(target_os = "windows")]
    {
        let ps = format!(
            "Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait('{}')",
            text.replace('\'', "''")
        );
        return match run_cmd("powershell.exe", &["-NoProfile", "-Command", &ps], 15).await {
            Ok((0, _, _)) => ActionOutcome::ok(json!({ "typed": text.len() })),
            Ok((_, _, err)) => ActionOutcome::err("input_error", err.trim()),
            Err(e) => ActionOutcome::err("input_error", e),
        };
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        match run_cmd("xdotool", &["type", "--", text], 15).await {
            Ok((0, _, _)) => ActionOutcome::ok(json!({ "typed": text.len() })),
            Ok((_, _, err)) => ActionOutcome::err("input_error", err.trim()),
            Err(e) => ActionOutcome::err("input_error", e),
        }
    }
}

async fn keyboard_hotkey(keys: &[String]) -> ActionOutcome {
    if keys.is_empty() {
        return ActionOutcome::err("invalid_args", "keys must not be empty");
    }
    #[cfg(target_os = "macos")]
    {
        if !mac::can_control() {
            return needs_grant("Accessibility");
        }
        return match mac::hotkey(keys).await {
            Ok(()) => ActionOutcome::ok(json!({ "keys": keys })),
            Err(e) => ActionOutcome::err("invalid_args", e),
        };
    }
    #[cfg(target_os = "windows")]
    {
        let mut seq = String::new();
        for (i, k) in keys.iter().enumerate() {
            if i + 1 < keys.len() {
                match k.to_lowercase().as_str() {
                    "ctrl" | "control" => seq.push('^'),
                    "alt" => seq.push('%'),
                    "shift" => seq.push('+'),
                    _ => {}
                }
            } else {
                seq.push_str(k);
            }
        }
        let ps = format!(
            "Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait('{}')",
            seq.replace('\'', "''")
        );
        return match run_cmd("powershell.exe", &["-NoProfile", "-Command", &ps], 10).await {
            Ok((0, _, _)) => ActionOutcome::ok(json!({ "keys": keys })),
            Ok((_, _, err)) => ActionOutcome::err("input_error", err.trim()),
            Err(e) => ActionOutcome::err("input_error", e),
        };
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let combo = keys.join("+");
        match run_cmd("xdotool", &["key", &combo], 10).await {
            Ok((0, _, _)) => ActionOutcome::ok(json!({ "keys": keys })),
            Ok((_, _, err)) => ActionOutcome::err("input_error", err.trim()),
            Err(e) => ActionOutcome::err("input_error", e),
        }
    }
}

async fn shell_exec(command: &str, cwd: Option<&str>, timeout_secs: u64) -> ActionOutcome {
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-Command", command]);
        c
    };
    #[cfg(not(target_os = "windows"))]
    let mut cmd = {
        let mut c = Command::new("sh");
        c.args(["-c", command]);
        c
    };

    // A command that ran out of time, or whose owner signed out, does not go on by itself.
    cmd.kill_on_drop(true);
    if let Some(dir) = cwd {
        if !dir.trim().is_empty() {
            cmd.current_dir(dir);
        }
    }

    match tokio::time::timeout(Duration::from_secs(timeout_secs.clamp(1, 600)), cmd.output()).await {
        Ok(Ok(out)) => ActionOutcome::ok(json!({
            "exit_code": out.status.code().unwrap_or(-1),
            "stdout": String::from_utf8_lossy(&out.stdout),
            "stderr": String::from_utf8_lossy(&out.stderr),
        })),
        Ok(Err(e)) => ActionOutcome::err("shell_error", format!("Failed to spawn shell: {e}")),
        Err(_) => ActionOutcome::err("timeout", format!("Command timed out after {timeout_secs}s")),
    }
}

async fn check_os_permissions() -> ActionOutcome {
    #[cfg(target_os = "macos")]
    {
        return ActionOutcome::ok(json!({
            "os": "macos",
            "accessibility": mac::can_control(),
            "screen_recording": mac::can_see_screen(),
        }));
    }
    #[cfg(not(target_os = "macos"))]
    {
        ActionOutcome::ok(json!({
            "os": std::env::consts::OS,
            "accessibility": true,
            "screen_recording": true,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::PermissionLevel;

    #[tokio::test]
    async fn ask_policy_blocks_without_approval_and_allows_with_approval() {
        let dir = std::env::temp_dir().join(format!("zev-act-test-{}", std::process::id()));
        let file = dir.join("hello.txt");
        let file_s = file.to_string_lossy().to_string();
        let policy = ComputerControlPolicy::default();

        let blocked = execute_action(
            &policy,
            &DesktopAction::FileWrite {
                path: file_s.clone(),
                content: "hi".into(),
                append: false,
            },
            false,
        )
        .await;
        assert!(!blocked.ok);
        assert_eq!(blocked.code.as_deref(), Some("approval_required"));

        let ok = execute_action(
            &policy,
            &DesktopAction::FileWrite {
                path: file_s.clone(),
                content: "hi zev".into(),
                append: false,
            },
            true,
        )
        .await;
        assert!(ok.ok);

        let read = execute_action(
            &policy,
            &DesktopAction::FileRead {
                path: file_s.clone(),
                max_bytes: None,
            },
            true,
        )
        .await;
        assert!(read.ok);
        assert_eq!(read.data["content"], "hi zev");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn deny_policy_blocks_even_if_approved_flag_set() {
        let policy = ComputerControlPolicy {
            always_allow_all: false,
            shell_commands: PermissionLevel::Deny,
            ..Default::default()
        };
        let res = execute_action(
            &policy,
            &DesktopAction::ShellExec {
                command: "echo should_not_run".into(),
                cwd: None,
                timeout_secs: Some(5),
            },
            true,
        )
        .await;
        assert!(!res.ok);
        assert_eq!(res.code.as_deref(), Some("permission_denied"));
    }

    #[tokio::test]
    async fn always_allow_all_runs_shell_and_delete_without_prompt() {
        let dir = std::env::temp_dir().join(format!("zev-act-allow-{}", std::process::id()));
        let file = dir.join("temp.txt");
        let file_s = file.to_string_lossy().to_string();
        let policy = ComputerControlPolicy {
            always_allow_all: true,
            files_delete_move: PermissionLevel::Deny,
            shell_commands: PermissionLevel::Deny,
            ..Default::default()
        };

        let w = execute_action(
            &policy,
            &DesktopAction::FileWrite {
                path: file_s.clone(),
                content: "ok".into(),
                append: false,
            },
            false,
        )
        .await;
        assert!(w.ok);

        let sh = execute_action(
            &policy,
            &DesktopAction::ShellExec {
                command: "echo zev_ok".into(),
                cwd: None,
                timeout_secs: Some(5),
            },
            false,
        )
        .await;
        assert!(sh.ok);
        assert!(sh.data["stdout"].as_str().unwrap_or("").contains("zev_ok"));

        let del = execute_action(
            &policy,
            &DesktopAction::FileDelete {
                path: file_s,
                recursive: false,
            },
            false,
        )
        .await;
        assert!(del.ok);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
