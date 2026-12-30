//! Restricted local Claude relay for sandboxed skill tests (ADR 0065).
//!
//! The owner's Claude login stays in botd. An opted-in sandbox command talks to
//! this relay with a short-lived run token. The relay forwards only Anthropic
//! message calls, applies usage limits, and writes an audit line without secrets.

use crate::AppState;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
};

const RUN_REQUESTS: u32 = 40;
const DAY_REQUESTS: u32 = 200;
const BODY_MAX: usize = 2 * 1024 * 1024;
const HOST: &str = "api.anthropic.com";

struct Run {
    bot: String,
    until: u64,
    used: u32,
}

struct State {
    data: PathBuf,
    runs: HashMap<String, Run>,
    day: String,
    day_used: HashMap<String, u32>,
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();

fn state() -> &'static Mutex<State> {
    STATE.get_or_init(|| {
        Mutex::new(State {
            data: PathBuf::new(),
            runs: HashMap::new(),
            day: String::new(),
            day_used: HashMap::new(),
        })
    })
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn today() -> String {
    chrono::Utc::now().format("%Y-%m-%d").to_string()
}

/// One opted-in command. The token is not the owner's Claude login.
pub struct Session {
    pub token: String,
    pub env: Vec<(String, String)>,
}

pub async fn start(directory: &Path) -> std::io::Result<()> {
    {
        let mut state = state().lock().unwrap();
        state.data = directory.to_path_buf();
    }
    let path = directory.join("claude-relay.sock");
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            tokio::spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(300), serve(client)).await;
            });
        }
    });
    Ok(())
}

/// Start a relay run for this bot. Fails when Claude is not connected.
pub fn begin(app: &AppState, bot: &str, seconds: u64) -> Result<Session, String> {
    if crate::adapters::cli_model::claude_token(&app.cfg.data_dir).is_none() {
        return Err("Claude is not connected. Connect it under Settings, AI connections, then run the test again.".into());
    }
    issue(bot, seconds)
}

fn issue(bot: &str, seconds: u64) -> Result<Session, String> {
    let token: String = crate::random_bytes(18).iter().map(|b| format!("{b:02x}")).collect();
    let mut state = state().lock().unwrap();
    state.runs.retain(|_, run| run.until > now());
    state.runs.insert(
        token.clone(),
        Run {
            bot: bot.into(),
            until: now() + seconds.max(30),
            used: 0,
        },
    );
    Ok(Session {
        env: vec![
            ("ANTHROPIC_BASE_URL".into(), "http://127.0.0.1:18081".into()),
            ("ANTHROPIC_API_KEY".into(), token.clone()),
            ("ANTHROPIC_AUTH_TOKEN".into(), token.clone()),
            ("CLAUDE_CODE_OAUTH_TOKEN".into(), token.clone()),
            ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".into(), "1".into()),
        ],
        token,
    })
}

pub fn end(token: &str) {
    state().lock().unwrap().runs.remove(token);
}

async fn serve(mut client: UnixStream) -> std::io::Result<()> {
    loop {
        let Some(request) = read_request(&mut client).await? else {
            return Ok(());
        };
        let reply = handle(&request).await;
        write_reply(&mut client, &reply).await?;
        if request.close {
            return Ok(());
        }
    }
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    close: bool,
}

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

async fn read_request(client: &mut UnixStream) -> std::io::Result<Option<Request>> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    while buf.len() < 16_384 {
        let n = client.read(&mut byte).await?;
        if n == 0 {
            return Ok(None);
        }
        buf.push(byte[0]);
        if buf.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    if !buf.ends_with(b"\r\n\r\n") {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.split("\r\n");
    let start = lines.next().unwrap_or("");
    let mut parts = start.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut headers = Vec::new();
    let mut length = 0usize;
    let mut close = false;
    for line in lines {
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else { continue };
        let name = name.trim().to_string();
        let value = value.trim().to_string();
        if name.eq_ignore_ascii_case("content-length") {
            length = value.parse().unwrap_or(0);
        }
        if name.eq_ignore_ascii_case("connection") && value.eq_ignore_ascii_case("close") {
            close = true;
        }
        headers.push((name, value));
    }
    if length > BODY_MAX {
        return Ok(Some(Request { method, path, headers, body: vec![], close: true }));
    }
    let mut body = vec![0u8; length];
    if length > 0 {
        client.read_exact(&mut body).await?;
    }
    Ok(Some(Request { method, path, headers, body, close }))
}

async fn handle(request: &Request) -> Reply {
    if request.body.len() > BODY_MAX || (request.body.is_empty() && request.headers.iter().any(|(n, v)| n.eq_ignore_ascii_case("content-length") && v.parse::<usize>().unwrap_or(0) > BODY_MAX)) {
        return plain(413, "Request is too large");
    }
    let Some(token) = request_token(request) else {
        audit("-", &request.method, &request.path, 401, 0);
        return plain(401, "This Claude relay needs a live test token");
    };
    let bot = {
        let mut state = state().lock().unwrap();
        let day = today();
        if state.day != day {
            state.day = day;
            state.day_used.clear();
        }
        let Some(run) = state.runs.get_mut(&token) else {
            drop(state);
            audit("-", &request.method, &request.path, 401, 0);
            return plain(401, "This Claude relay needs a live test token");
        };
        if run.until <= now() {
            let bot = run.bot.clone();
            state.runs.remove(&token);
            drop(state);
            audit(&bot, &request.method, &request.path, 401, 0);
            return plain(401, "This Claude relay token has ended");
        }
        if run.used >= RUN_REQUESTS {
            let bot = run.bot.clone();
            drop(state);
            audit(&bot, &request.method, &request.path, 429, 0);
            return plain(429, "This test reached its Claude request limit");
        }
        let bot = run.bot.clone();
        run.used += 1;
        let day_used = state.day_used.entry(bot.clone()).or_insert(0);
        if *day_used >= DAY_REQUESTS {
            drop(state);
            audit(&bot, &request.method, &request.path, 429, 0);
            return plain(429, "This bot reached today's Claude relay limit");
        }
        *day_used += 1;
        bot
    };
    if !allowed(&request.method, &request.path) {
        audit(&bot, &request.method, &request.path, 403, 0);
        return plain(403, "The Claude relay allows only Anthropic message calls");
    }
    let data = state().lock().unwrap().data.clone();
    let Some(secret) = crate::adapters::cli_model::claude_token(&data) else {
        audit(&bot, &request.method, &request.path, 503, 0);
        return plain(503, "Claude is not connected");
    };
    match forward(request, &secret).await {
        Ok(reply) => {
            audit(&bot, &request.method, &request.path, reply.status, reply.body.len());
            reply
        }
        Err(_) => {
            audit(&bot, &request.method, &request.path, 502, 0);
            plain(502, "The Claude relay could not reach Anthropic")
        }
    }
}

fn request_token(request: &Request) -> Option<String> {
    for (name, value) in &request.headers {
        if name.eq_ignore_ascii_case("x-api-key") && !value.is_empty() {
            return Some(value.clone());
        }
        if name.eq_ignore_ascii_case("authorization") {
            let token = value.strip_prefix("Bearer ").or_else(|| value.strip_prefix("bearer ")).unwrap_or(value);
            if !token.is_empty() {
                return Some(token.trim().to_string());
            }
        }
    }
    None
}

fn allowed(method: &str, path: &str) -> bool {
    let path = path.split('?').next().unwrap_or(path);
    matches!(
        (method, path),
        ("POST", "/v1/messages") | ("POST", "/v1/messages/count_tokens") | ("GET", "/v1/models")
    )
}

async fn forward(request: &Request, secret: &str) -> Result<Reply, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(280))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    let url = format!("https://{HOST}{}", request.path);
    let mut builder = match request.method.as_str() {
        "GET" => client.get(url),
        "POST" => client.post(url),
        _ => return Err("method".into()),
    };
    for (name, value) in &request.headers {
        let low = name.to_ascii_lowercase();
        if matches!(low.as_str(), "host" | "authorization" | "x-api-key" | "content-length" | "connection" | "proxy-connection" | "transfer-encoding") {
            continue;
        }
        builder = builder.header(name, value);
    }
    if secret.starts_with("sk-ant-api") {
        builder = builder.header("x-api-key", secret);
    } else {
        builder = builder.header("authorization", format!("Bearer {secret}"));
    }
    builder = builder.header("host", HOST);
    if !request.body.is_empty() {
        builder = builder.body(request.body.clone());
    }
    let response = builder.send().await.map_err(|e| e.to_string())?;
    let status = response.status().as_u16();
    let mut headers = Vec::new();
    for (name, value) in response.headers() {
        let low = name.as_str();
        if matches!(low, "connection" | "transfer-encoding" | "content-length") {
            continue;
        }
        if let Ok(value) = value.to_str() {
            headers.push((name.to_string(), value.to_string()));
        }
    }
    let body = response.bytes().await.map_err(|e| e.to_string())?.to_vec();
    Ok(Reply { status, headers, body })
}

fn plain(status: u16, text: &str) -> Reply {
    Reply {
        status,
        headers: vec![("content-type".into(), "text/plain".into())],
        body: text.as_bytes().to_vec(),
    }
}

async fn write_reply(client: &mut UnixStream, reply: &Reply) -> std::io::Result<()> {
    let mut head = format!("HTTP/1.1 {} OK\r\n", reply.status);
    // Reason phrase is ignored by clients; keep the status code exact.
    head = format!("HTTP/1.1 {}\r\n", reply.status);
    for (name, value) in &reply.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(&format!("content-length: {}\r\nconnection: close\r\n\r\n", reply.body.len()));
    client.write_all(head.as_bytes()).await?;
    client.write_all(&reply.body).await?;
    client.shutdown().await?;
    Ok(())
}

fn audit(bot: &str, method: &str, path: &str, status: u16, bytes: usize) {
    let data = state().lock().unwrap().data.clone();
    if data.as_os_str().is_empty() {
        return;
    }
    let path_only = path.split('?').next().unwrap_or(path);
    let line = serde_json::json!({
        "at": now(),
        "bot": bot,
        "method": method,
        "path": path_only,
        "status": status,
        "bytes": bytes,
    });
    let file = data.join("claude-relay.log");
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    if let Ok(mut out) = options.open(file) {
        use std::io::Write;
        let _ = writeln!(out, "{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn call(path: &Path, request: &str) -> String {
        let mut stream = UnixStream::connect(path).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut out = String::new();
        let _ = tokio::time::timeout(Duration::from_secs(2), stream.read_to_string(&mut out)).await;
        out
    }

    #[tokio::test]
    async fn relay_refuses_without_a_live_token_and_blocks_other_paths() {
        let dir = std::env::temp_dir().join(format!("zev-relay-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        start(&dir).await.unwrap();
        let sock = dir.join("claude-relay.sock");
        let denied = call(&sock, "POST /v1/messages HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
        assert!(denied.contains("401"), "{denied}");
        let session = issue("bot-test", 60).unwrap();
        let blocked = call(
            &sock,
            &format!(
                "POST /v1/organizations HTTP/1.1\r\nHost: 127.0.0.1\r\nx-api-key: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                session.token
            ),
        )
        .await;
        assert!(blocked.contains("403"), "{blocked}");
        assert!(!blocked.contains(&session.token));
        let log = std::fs::read_to_string(dir.join("claude-relay.log")).unwrap_or_default();
        assert!(log.contains("\"status\":401") || log.contains("\"status\": 401"), "{log}");
        assert!(!log.contains(&session.token), "{log}");
        end(&session.token);
        let ended = call(
            &sock,
            &format!(
                "GET /v1/models HTTP/1.1\r\nHost: 127.0.0.1\r\nauthorization: Bearer {}\r\nConnection: close\r\n\r\n",
                session.token
            ),
        )
        .await;
        assert!(ended.contains("401"), "{ended}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_message_calls_are_allowed() {
        assert!(allowed("POST", "/v1/messages"));
        assert!(allowed("POST", "/v1/messages?beta=true"));
        assert!(allowed("GET", "/v1/models"));
        assert!(!allowed("POST", "/v1/organizations"));
        assert!(!allowed("CONNECT", "api.anthropic.com:443"));
        assert!(!allowed("GET", "https://example.com/"));
    }
}
