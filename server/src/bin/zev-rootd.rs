//! Root executor for owner-approved server administration.
//!
//! Runs as root outside botd's sandbox and listens on a Unix socket that only
//! the botd binary of the configured service user may use. Every command is
//! checked again by the owner guard: a command that can change the server runs
//! only when botd reports the owner's explicit approval. Every request is
//! appended to an audit log. Closing the connection (Stop) kills the command.
#[path = "../server_guard.rs"]
#[allow(dead_code)]
mod server_guard;

use std::{
    io::Write,
    os::unix::{fs::PermissionsExt, process::CommandExt as _},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    process::Command,
};

fn env(key: &str, default: &str) -> String {
    std::env::var(key).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| default.into())
}

/// Numeric id of a user or group from /etc/passwd or /etc/group.
fn lookup(file: &str, name: &str) -> Option<u32> {
    std::fs::read_to_string(file).ok()?.lines().find_map(|line| {
        let mut f = line.split(':');
        (f.next()? == name).then(|| f.nth(1)?.parse().ok())?
    })
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let socket = env("ZEV_ROOT_SOCKET", "/run/zev-root/root.sock");
    let user = env("ZEV_ROOT_CLIENT_USER", "zev");
    // No guess: only this exact program may ask for root commands.
    let exe = env("ZEV_ROOT_CLIENT_EXE", "");
    if !exe.starts_with('/') {
        return Err(std::io::Error::other("Set ZEV_ROOT_CLIENT_EXE to the full path of botd"));
    }
    let uid = lookup("/etc/passwd", &user).ok_or_else(|| std::io::Error::other("Unknown client user"))?;
    let gid = lookup("/etc/group", &user).ok_or_else(|| std::io::Error::other("Unknown client group"))?;
    let path = std::path::Path::new(&socket);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        std::os::unix::fs::chown(dir, Some(0), Some(gid))?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o750))?;
    }
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    std::os::unix::fs::chown(path, Some(0), Some(gid))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660))?;
    eprintln!("zev-rootd listening on {socket} for {user}");
    loop {
        let (stream, _) = listener.accept().await?;
        let exe = exe.clone();
        tokio::spawn(async move {
            let _ = serve(stream, uid, &exe).await;
        });
    }
}

fn trusted(stream: &UnixStream, uid: u32, exe: &str) -> bool {
    let Ok(cred) = stream.peer_cred() else { return false };
    if cred.uid() != uid {
        return false;
    }
    let Some(pid) = cred.pid() else { return false };
    std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|p| {
        let p = p.to_string_lossy();
        p.trim_end_matches(" (deleted)") == exe
    })
}

async fn serve(stream: UnixStream, uid: u32, exe: &str) -> std::io::Result<()> {
    if !trusted(&stream, uid, exe) {
        audit(&serde_json::json!({"refused":"untrusted client"}));
        return Ok(());
    }
    let (input, mut output) = stream.into_split();
    let mut input = BufReader::new(input);
    let mut line = String::new();
    if (&mut input).take(40_001).read_line(&mut line).await? > 40_000 {
        return Ok(());
    }
    let request: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
    let command = request["command"].as_str().filter(|c| !c.trim().is_empty() && c.len() <= 32_000);
    let approved = request["approved"] == true;
    let seconds = request["seconds"].as_u64().unwrap_or(300).clamp(1, 3600);
    let mut response = match command {
        None => serde_json::json!({"error":"Invalid host command"}),
        Some(command) => match server_guard::authorize(command, approved) {
            Err(e) => {
                audit(&serde_json::json!({"command":command,"approved":approved,"refused":e}));
                serde_json::json!({"error":e})
            }
            Ok(review) => {
                let started = std::time::Instant::now();
                // The owner's Stop closes the connection: that ends the command too.
                let mut probe = [0u8; 1];
                let result = tokio::select! {
                    r = execute(command, seconds) => r,
                    _ = input.read(&mut probe) => serde_json::json!({"error":"Stopped by the owner. The command was killed; check its partial effects."}),
                };
                audit(&serde_json::json!({"command":command,"approved":approved,"readOnly":review.read_only,"seconds":started.elapsed().as_secs(),"error":result.get("error")}));
                result
            }
        },
    };
    response["guard"] = serde_json::json!(server_guard::GUARD);
    output.write_all(format!("{response}\n").as_bytes()).await?;
    Ok(())
}

fn audit(entry: &serde_json::Value) {
    let path = env("ZEV_ROOT_AUDIT_LOG", "/var/log/zev-root.log");
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    if let Ok(mut file) = options.open(path) {
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut entry = entry.clone();
        entry["at"] = serde_json::json!(at);
        let _ = writeln!(file, "{entry}");
    }
}

struct Reader {
    task: tokio::task::JoinHandle<()>,
    bytes: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
}
impl Drop for Reader {
    fn drop(&mut self) {
        self.task.abort();
    }
}
fn drain(mut source: impl tokio::io::AsyncRead + Unpin + Send + 'static) -> Reader {
    let bytes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let copy = bytes.clone();
    let task = tokio::spawn(async move {
        let mut chunk = [0u8; 4096];
        while let Ok(n) = source.read(&mut chunk).await {
            if n == 0 {
                break;
            }
            let mut bytes = copy.lock().unwrap();
            let length = n.min(65536usize.saturating_sub(bytes.len()));
            bytes.extend_from_slice(&chunk[..length]);
        }
    });
    Reader { task, bytes }
}

/// Kills the command's whole process group when it finishes, times out or is stopped.
struct Group(Option<u32>);
impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            let _ = std::process::Command::new("/bin/kill")
                .args(["-KILL", "--", &format!("-{pid}")])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

async fn execute(script: &str, seconds: u64) -> serde_json::Value {
    let mut command = Command::new("/bin/bash");
    command
        .args(["-s"])
        .current_dir("/root")
        .env_clear()
        .env("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin")
        .env("HOME", "/root")
        .env("LANG", "C.UTF-8")
        .env("SYSTEMD_PAGER", "")
        .env("PAGER", "cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command.as_std_mut().process_group(0);
    let mut group = Group(None);
    let result = async {
        let mut child = command.spawn()?;
        group.0 = child.id();
        let out = drain(child.stdout.take().unwrap());
        let err = drain(child.stderr.take().unwrap());
        let mut input = child.stdin.take().unwrap();
        input.write_all(script.as_bytes()).await?;
        drop(input);
        let status = child.wait().await?;
        // Finished normally: background jobs it started on purpose keep running.
        group.0 = None;
        for reader in [&out, &err] {
            let start = tokio::time::Instant::now();
            while !reader.task.is_finished() && start.elapsed() < Duration::from_millis(100) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
        let text = format!(
            "Exit: {}\n{}{}",
            status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.bytes.lock().unwrap()),
            String::from_utf8_lossy(&err.bytes.lock().unwrap())
        );
        Ok::<_, std::io::Error>(if status.success() {
            serde_json::json!({"output":text})
        } else {
            serde_json::json!({"error":"Command exited unsuccessfully","output":text})
        })
    };
    let value = match tokio::time::timeout(Duration::from_secs(seconds), result).await {
        Ok(Ok(value)) => value,
        Ok(Err(_)) => serde_json::json!({"error":"Cannot execute host command"}),
        Err(_) => serde_json::json!({"error":"Host command timed out and was killed. Check its partial effects before repeating."}),
    };
    drop(group);
    value
}
