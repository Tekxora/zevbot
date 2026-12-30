//! Namespace-local public proxy bridge and optional persistent command worker.
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream, UnixListener, UnixStream},
    process::Command,
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:18080").await?;
    std::fs::write("/tmp/.zev-egress-ready", b"ready")?;
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            tokio::spawn(async move {
                if let Ok(mut upstream) = UnixStream::connect("/egress.sock").await {
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                }
            });
        }
    });
    // Local Claude relay. The sandbox has no host loopback, so this bridge is the
    // only way an opted-in command reaches the relay. Without a live run token the
    // relay refuses the call.
    if let Ok(relay) = TcpListener::bind("127.0.0.1:18081").await {
        tokio::spawn(async move {
            while let Ok((mut client, _)) = relay.accept().await {
                tokio::spawn(async move {
                    if let Ok(mut upstream) = UnixStream::connect("/claude-relay.sock").await {
                        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                    }
                });
            }
        });
    }
    if std::env::args().nth(1).as_deref() == Some("--computer") {
        let stream = UnixStream::connect("/control.sock").await?;
        let (input, mut output) = stream.into_split();
        let mut input = BufReader::new(input);
        let mut previews = std::collections::HashMap::new();
        loop {
            let mut line = String::new();
            let size = (&mut input).take(40001).read_line(&mut line).await?;
            if size == 0 {
                return Ok(());
            }
            if size > 40000 {
                return Err(std::io::Error::other("Command request too large"));
            }
            let request: serde_json::Value = serde_json::from_str(&line)?;
            if let Some(port) = request.get("preview") {
                let response = preview(port.as_u64(), &mut previews);
                output
                    .write_all(serde_json::to_string(&response)?.as_bytes())
                    .await?;
                output.write_all(b"\n").await?;
                continue;
            }
            let script = request["command"]
                .as_str()
                .filter(|s| s.len() <= 32000)
                .ok_or_else(|| std::io::Error::other("Invalid command"))?;
            let seconds = request["seconds"].as_u64().unwrap_or(120).clamp(1, 3600);
            let env = relay_env(&request["env"]);
            let response = execute(script, seconds, &env).await;
            output
                .write_all(serde_json::to_string(&response)?.as_bytes())
                .await?;
            output.write_all(b"\n").await?;
        }
    }
    std::future::pending::<()>().await;
    Ok(())
}
/// Where the trusted browser reaches a port of this computer: ZevBot's egress proxy connects to the
/// socket, checks that this computer is listening on it, and the bytes are relayed to the port.
const PREVIEWS: &str = "/outputs/.preview";

fn preview(
    port: Option<u64>,
    open: &mut std::collections::HashMap<u16, tokio::task::JoinHandle<()>>,
) -> serde_json::Value {
    let Some(port) = port.and_then(|p| u16::try_from(p).ok()).filter(|p| *p >= 1024) else {
        return serde_json::json!({"error":"Preview port must be between 1024 and 65535"});
    };
    let path = format!("{PREVIEWS}/{port}.sock");
    let _ = std::fs::create_dir_all(PREVIEWS);
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(_) => return serde_json::json!({"error":"Cannot open the preview socket"}),
    };
    let task = tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            tokio::spawn(async move {
                if let Ok(mut upstream) = TcpStream::connect(("127.0.0.1", port)).await {
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                }
            });
        }
    });
    if let Some(old) = open.insert(port, task) {
        old.abort();
    }
    serde_json::json!({"output": path})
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
/// Only the relay settings an opted-in run may receive. Anything else is ignored.
fn relay_env(value: &serde_json::Value) -> Vec<(String, String)> {
    const ALLOW: &[&str] = &[
        "ANTHROPIC_BASE_URL",
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
    ];
    let Some(map) = value.as_object() else { return vec![] };
    ALLOW
        .iter()
        .filter_map(|key| {
            let text = map.get(*key)?.as_str()?;
            (text.len() <= 200 && !text.contains(['\n', '\0'])).then(|| ((*key).to_string(), text.to_string()))
        })
        .collect()
}

async fn execute(script: &str, seconds: u64, env: &[(String, String)]) -> serde_json::Value {
    let mut command = Command::new("/bin/bash");
    command
        .args(["-s"])
        .current_dir("/workspace")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (key, value) in env {
        command.env(key, value);
    }
    let result = async {
        let mut child = command.spawn()?;
        let out = drain(child.stdout.take().unwrap());
        let err = drain(child.stderr.take().unwrap());
        let mut input = child.stdin.take().unwrap();
        input.write_all(script.as_bytes()).await?;
        drop(input);
        let status = child.wait().await?;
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
    match tokio::time::timeout(Duration::from_secs(seconds), result).await {
        Ok(Ok(value)) => value,
        Ok(Err(_)) => serde_json::json!({"error":"Cannot execute isolated command"}),
        Err(_) => {
            serde_json::json!({"error":"Action timed out. External outcomes may be unknown; check before repeating a write."})
        }
    }
}
