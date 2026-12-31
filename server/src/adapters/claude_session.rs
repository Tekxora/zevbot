//! Claude account work with ZevBot's tools as native tools.
//!
//! One `claude -p` process serves a run: it keeps the conversation, its prompt cache and its
//! own context handling, so each round sends only what is new. ZevBot's tools reach Claude through
//! an MCP server inside botd. A tool call comes back to the broker as an ordinary proposal; the
//! broker checks and runs it, and its result answers the MCP call. Claude never executes
//! anything itself, and the broker stays the only executor.
//!
//! The broker still hands over the whole history every round. A session continues only while
//! that history extends what it already sent; anything else (a summary fold, a model switch, a
//! retry) starts a fresh session from the full history, so correctness never depends on the
//! cache.
//!
//! Antigravity's `agy` works the same way and shares this module: `Cli` holds the few differences,
//! and `antigravity::Stream` turns its output into Claude's.
use super::{AgentEvent, ModelError};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex as StdMutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    process::{Child, ChildStdin, Command},
    sync::{Mutex, OwnedMutexGuard, mpsc, oneshot},
};

/// The MCP server name: Claude sees a tool `x` as `mcp__zev__x`.
pub const SERVER: &str = "zev";
/// A session nobody used for this long is closed.
const IDLE: Duration = Duration::from_secs(20 * 60);
/// A bot's conversation with the owner stays ready longer: they often comes back within the hour.
const TALK_IDLE: Duration = Duration::from_secs(60 * 60);
/// Claude printed nothing at all for this long while working: the session is given up.
const SILENCE: Duration = if cfg!(test) { Duration::from_secs(20) } else { Duration::from_secs(15 * 60) };
/// Once Claude's message is complete, how long its remaining `task` calls may take to arrive.
const LATE_CALLS: Duration = Duration::from_millis(1500);
/// Tool calls that arrive this close together form one proposal (Claude runs read-only tools in parallel).
const BATCH: Duration = Duration::from_millis(250);
const MAX_SESSIONS: usize = 6;
/// Images carried into a fresh session from earlier history.
const MAX_IMAGES: usize = 4;
const NOT_RUN: &str = "This action was not run: the owner changed the instruction or the runtime skipped it. Do not assume it happened.";
use crate::vision::PRUNED;

/// On unless `ZEV_CLAUDE_SESSION=off`, which falls back to one structured proposal per call.
pub fn enabled() -> bool {
    crate::env("ZEV_CLAUDE_SESSION", "on") != "off"
}

/// Removes orphaned session directories left behind by a prior crashed or restarted `botd`.
/// Must be called once on startup before any Claude sessions are spawned.
pub fn cleanup_orphans(data_dir: &Path) -> usize {
    let mut removed = 0usize;
    for account in ["claude", super::antigravity::ID] {
        let Ok(entries) = std::fs::read_dir(crate::ai::directory(data_dir).join(account).join("sessions")) else { continue };
        for path in entries.flatten().map(|e| e.path()) {
            let gone = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
            removed += gone.is_ok() as usize;
        }
    }
    if removed > 0 {
        println!("AI sessions: cleaned up {removed} orphaned session dir(s).");
    }
    removed
}

/// The program behind a session.
#[derive(Clone, Copy, PartialEq)]
enum Cli {
    Claude,
    Antigravity,
}

impl Cli {
    /// A session's key begins with the connection its model belongs to.
    fn of(key: &str) -> Self {
        if key.starts_with("antigravity/") { Cli::Antigravity } else { Cli::Claude }
    }
    fn name(self) -> &'static str {
        match self {
            Cli::Claude => "Claude",
            Cli::Antigravity => "Antigravity",
        }
    }
    fn tool(self, name: &str) -> String {
        match self {
            Cli::Claude => format!("mcp__{SERVER}__{name}"),
            Cli::Antigravity => super::antigravity::tool_name(name),
        }
    }
    /// A message for the program, as one line of its input.
    fn user_line(self, blocks: Vec<Value>) -> String {
        match self {
            Cli::Claude => user_line(blocks),
            Cli::Antigravity => {
                // It takes text only.
                let text: Vec<&str> = blocks.iter().filter_map(|b| b["text"].as_str()).collect();
                format!("{}\n", json!({"event":"user","message":{"content":text.join("\n\n")}}))
            }
        }
    }
}

struct Call {
    id: String,
    name: String,
    arguments: Value,
    reply: oneshot::Sender<Value>,
}

struct Inner {
    cli: Cli,
    _child: Child,
    stdin: ChildStdin,
    lines: mpsc::UnboundedReceiver<String>,
    /// Lines already taken from `lines` that the next round still has to read.
    early: VecDeque<String>,
    /// Tool results given to Claude, and tool results Claude reported as received.
    given: usize,
    taken: usize,
    calls: mpsc::UnboundedReceiver<Call>,
    pending: HashMap<String, oneshot::Sender<Value>>,
    /// Fingerprints of the history messages Claude has seen.
    sent: Vec<u64>,
    stderr: Arc<StdMutex<String>>,
    usage: TurnUsageTracker,
}

struct Session {
    key: String,
    dir: PathBuf,
    inner: Arc<Mutex<Inner>>,
    used: StdMutex<Instant>,
    dead: AtomicBool,
    /// The MCP listener; it ends with the session.
    tasks: Vec<tokio::task::AbortHandle>,
}

impl Drop for Session {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn sessions() -> &'static StdMutex<Vec<Arc<Session>>> {
    static SESSIONS: OnceLock<StdMutex<Vec<Arc<Session>>>> = OnceLock::new();
    SESSIONS.get_or_init(Default::default)
}

fn interrupted(why: &str) -> ModelError {
    // "Model stream interrupted" is transient: the route asks again, which starts a new session.
    format!("Model stream interrupted: {why}").into()
}

/// What identifies a history message for continuation. System text is not part of it, and
/// neither is an assistant message's body: the broker may store our reply slightly changed.
fn fingerprint(m: &Value) -> Option<u64> {
    let role = m["role"].as_str()?;
    if role == "system" {
        return None;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    role.hash(&mut h);
    if role != "assistant" {
        m["tool_call_id"].as_str().unwrap_or("").hash(&mut h);
        text_of(&m["content"]).hash(&mut h);
    }
    Some(h.finish())
}

fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .filter(|t| *t != PRUNED)
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// (media type, base64 data) of the images in a message.
fn images_of(content: &Value) -> Vec<(String, String)> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let url = p["image_url"]["url"].as_str()?;
            let (media, data) = url.strip_prefix("data:")?.split_once(";base64,")?;
            Some((media.to_string(), data.to_string()))
        })
        .collect()
}

fn anthropic_image((media, data): &(String, String)) -> Value {
    json!({"type":"image","source":{"type":"base64","media_type":media,"data":data}})
}

/// The first message of a fresh session: the history so far, then the current request.
fn opening(messages: &[&Value]) -> Vec<Value> {
    if let [only] = messages
        && only["role"] == "user"
    {
        return super::provider::anthropic_blocks(&only["content"]);
    }
    let last_is_request = messages.last().is_some_and(|m| m["role"] == "user");
    let (earlier, request) = if last_is_request { (&messages[..messages.len() - 1], messages.last()) } else { (messages, None) };
    let mut text = String::from("The conversation and work so far, for context:\n\n");
    for m in earlier {
        match m["role"].as_str().unwrap_or("") {
            "assistant" => {
                let said = text_of(&m["content"]);
                if !said.trim().is_empty() {
                    text.push_str(&format!("<you>\n{said}\n</you>\n"));
                }
                for c in m["tool_calls"].as_array().into_iter().flatten() {
                    text.push_str(&format!(
                        "<tool_call name=\"{}\">{}</tool_call>\n",
                        c["function"]["name"].as_str().unwrap_or(""),
                        c["function"]["arguments"].as_str().unwrap_or("{}")
                    ));
                }
            }
            "tool" => text.push_str(&format!("<tool_result>\n{}\n</tool_result>\n", text_of(&m["content"]))),
            _ => text.push_str(&format!("<message>\n{}\n</message>\n", text_of(&m["content"]))),
        }
    }
    match request {
        Some(r) => text.push_str(&format!("\nThe current message:\n\n{}", text_of(&r["content"]))),
        None => text.push_str("\nContinue the work from here. The latest tool results are above; call the tools again where you need them."),
    }
    let mut blocks = vec![json!({"type":"text","text":text})];
    let mut images: Vec<(String, String)> = messages.iter().flat_map(|m| images_of(&m["content"])).collect();
    let skip = images.len().saturating_sub(MAX_IMAGES);
    images.drain(..skip);
    blocks.extend(images.iter().map(anthropic_image));
    blocks
}

fn user_line(blocks: Vec<Value>) -> String {
    format!("{}\n", json!({"type":"user","message":{"role":"user","content":blocks}}))
}

/// Serves ZevBot's tools over MCP on one connection from the relay.
async fn serve(stream: UnixStream, tools: Arc<Vec<Value>>, calls: mpsc::UnboundedSender<Call>) {
    let (read, write) = stream.into_split();
    let write = Arc::new(Mutex::new(write));
    let mut lines = BufReader::new(read).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(request) = serde_json::from_str::<Value>(&line) else { continue };
        let Some(id) = request.get("id").cloned() else { continue }; // a notification
        let respond = |result: Value| {
            let write = write.clone();
            let id = id.clone();
            async move {
                let line = format!("{}\n", json!({"jsonrpc":"2.0","id":id,"result":result}));
                let _ = write.lock().await.write_all(line.as_bytes()).await;
            }
        };
        match request["method"].as_str().unwrap_or("") {
            "initialize" => {
                let version = request["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18");
                respond(json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"zev","version":"1"}})).await;
            }
            "tools/list" => {
                let list: Vec<Value> = tools
                    .iter()
                    .map(|t| {
                        let mut v = json!({"name":t["function"]["name"],"description":t["function"]["description"],"inputSchema":t["function"]["parameters"]});
                        // Claude sends calls of a read-only tool together and others one by one.
                        // Several sub-agents asked for in one reply start together.
                        if v["name"] == "task" {
                            v["annotations"] = json!({"readOnlyHint":true});
                        }
                        v
                    })
                    .collect();
                respond(json!({"tools":list})).await;
            }
            "tools/call" => {
                let (tx, rx) = oneshot::channel();
                let call = Call {
                    id: format!("zev-{}", crate::short_id()),
                    name: request["params"]["name"].as_str().unwrap_or("").to_string(),
                    arguments: request["params"]["arguments"].clone(),
                    reply: tx,
                };
                let sent = calls.send(call).is_ok();
                let write = write.clone();
                let id = id.clone();
                tokio::spawn(async move {
                    let result = match (sent, rx.await) {
                        (true, Ok(result)) => cap_mcp_result(result),
                        _ => json!({"content":[{"type":"text","text":NOT_RUN}],"isError":true}),
                    };
                    let line = format!("{}\n", json!({"jsonrpc":"2.0","id":id,"result":result}));
                    let _ = write.lock().await.write_all(line.as_bytes()).await;
                });
            }
            "ping" => respond(json!({})).await,
            _ => {
                let line = format!("{}\n", json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}));
                let _ = write.lock().await.write_all(line.as_bytes()).await;
            }
        }
    }
}

/// Maximum characters for a single MCP tool output text block (~10k-20k tokens).
/// Keeps single noisy tool calls from blowing out prompt context while leaving multi-hour runs unlimited.
const MAX_MCP_RESULT_CHARS: usize = 40_000;

fn cap_mcp_result(mut result: Value) -> Value {
    if let Some(items) = result.get_mut("content").and_then(Value::as_array_mut) {
        for item in items {
            if item["type"] == "text"
                && let Some(text) = item["text"].as_str()
                && text.len() > MAX_MCP_RESULT_CHARS
            {
                let head_end = text.floor_char_boundary(MAX_MCP_RESULT_CHARS * 3 / 4);
                let tail_start = text.ceil_char_boundary(text.len().saturating_sub(MAX_MCP_RESULT_CHARS / 5));
                let omitted = text.len().saturating_sub(head_end + (text.len() - tail_start));
                let truncated = format!(
                    "{}\n\n[... {omitted} bytes omitted from this single tool output to protect context/rate limits. Read specific ranges or write output to a file if you need the rest ...]\n\n{}",
                    &text[..head_end],
                    &text[tail_start..]
                );
                item["text"] = json!(truncated);
            }
        }
    }
    result
}

async fn start(
    base: &Path,
    key: &str,
    system: &str,
    tools: &[Value],
    spawn: &(dyn Fn(&Path) -> Result<Command, String> + Sync),
) -> Result<Arc<Session>, ModelError> {
    let dir = base.join(crate::short_id());
    std::fs::create_dir_all(&dir).map_err(|_| "Cannot prepare the Claude session")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    let cli = Cli::of(key);
    let who = cli.name();
    let tool_note = match (tools.is_empty(), cli) {
        (true, Cli::Antigravity) => "\n\nYou have no tools here. Answer in text.".to_string(),
        _ => format!("\n\nYour tools come from the \"{SERVER}\" server: a tool named in these instructions as `x` is `{}`. They are your only tools.", cli.tool("x")),
    };
    std::fs::write(dir.join("system.md"), format!("{}{tool_note}", without_mark(system))).map_err(|_| "Cannot prepare the Claude session")?;
    let listener = UnixListener::bind(dir.join("mcp.sock")).map_err(|_| "Cannot open ZevBot's tools for Claude")?;
    let mut command = spawn(&dir).map_err(ModelError::from)?;
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let mut child = command.spawn().map_err(|_| format!("The {who} CLI is not installed or could not start"))?;
    let stdin = child.stdin.take().ok_or("Cannot talk to the Claude CLI")?;
    let stdout = child.stdout.take().ok_or("Cannot read the Claude CLI")?;
    let mut stderr = child.stderr.take().ok_or("Cannot read the Claude CLI")?;
    let (line_tx, lines) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut out = BufReader::new(stdout).lines();
        let mut stream = super::antigravity::Stream::default();
        while let Ok(Some(line)) = out.next_line().await {
            if cli == Cli::Antigravity {
                if stream.read(&line).into_iter().any(|v| line_tx.send(v.to_string()).is_err()) {
                    break;
                }
                continue;
            }
            if line_tx.send(line).is_err() {
                break;
            }
        }
    });
    let errors = Arc::new(StdMutex::new(String::new()));
    let kept = errors.clone();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 4096];
        while let Ok(n) = stderr.read(&mut buf).await {
            if n == 0 {
                break;
            }
            let mut e = kept.lock().unwrap();
            e.push_str(&String::from_utf8_lossy(&buf[..n]));
            if e.len() > 4000 {
                let cut = e.len() - 2000;
                let cut = (cut..e.len()).find(|i| e.is_char_boundary(*i)).unwrap_or(e.len());
                e.drain(..cut);
            }
        }
    });
    let (call_tx, calls) = mpsc::unbounded_channel();
    let tools = Arc::new(tools.to_vec());
    let accept = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(serve(stream, tools.clone(), call_tx.clone()));
        }
    });
    Ok(Arc::new(Session {
        key: key.into(),
        dir,
        inner: Arc::new(Mutex::new(Inner {
            cli,
            _child: child,
            stdin,
            lines,
            early: VecDeque::new(),
            given: 0,
            taken: 0,
            calls,
            pending: HashMap::new(),
            sent: vec![],
            stderr: errors,
            usage: TurnUsageTracker::default(),
        })),
        used: StdMutex::new(Instant::now()),
        dead: AtomicBool::new(false),
        tasks: vec![accept.abort_handle()],
    }))
}

fn idle_limit(key: &str) -> Duration {
    // Workers and helpers close when they end, so an idle marked session is a conversation.
    if is_sub_agent(key) { TALK_IDLE } else { IDLE }
}

/// Closes every session nobody used for its time limit.
pub fn sweep() {
    sessions().lock().unwrap().retain(|s| s.inner.try_lock().is_err() || (!s.dead.load(Ordering::SeqCst) && s.used.lock().unwrap().elapsed() < idle_limit(&s.key)));
}

/// Starts Claude for a conversation before its first message is there. It costs no tokens:
/// nothing is sent until then. Does nothing when the conversation already has a session.
pub async fn prepare(
    base: &Path,
    key: &str,
    head: &[Value],
    tools: &[Value],
    spawn: &(dyn Fn(&Path) -> Result<Command, String> + Sync),
) -> Result<(), ModelError> {
    let key = session_key_for(key, head, tools);
    if has_live_session_for_key(&key) {
        return Ok(());
    }
    let session = start(base, &key, &system_text(head), tools, spawn).await?;
    remember(session);
    Ok(())
}

/// The prepared session of this conversation, not used yet.
fn prepared(key: &str) -> Option<(Arc<Session>, OwnedMutexGuard<Inner>)> {
    let list = sessions().lock().unwrap();
    list.iter().filter(|s| s.key == key && !s.dead.load(Ordering::SeqCst)).find_map(|s| {
        let mut guard = s.inner.clone().try_lock_owned().ok()?;
        let running = guard._child.try_wait().is_ok_and(|exit| exit.is_none());
        (guard.sent.is_empty() && running).then(|| (s.clone(), guard))
    })
}

/// A last line that tells two sub-agents with the same instructions apart. It names the session
/// and is not sent to the model, so all of them share one cached prompt.
const MARK: &str = "\n<<sub-agent ";
pub fn marked(system: &str, id: &str) -> String {
    format!("{system}{MARK}{id}>>")
}
fn without_mark(system: &str) -> &str {
    system.rfind(MARK).filter(|_| system.ends_with(">>")).map_or(system, |at| &system[..at])
}

fn system_text(history: &[Value]) -> String {
    history.iter().filter(|m| m["role"] == "system").map(|m| text_of(&m["content"])).collect::<Vec<_>>().join("\n\n")
}

/// A live session of this key whose sent history the new history extends, locked for this call.
fn continuing(key: &str, prints: &[u64]) -> Option<(Arc<Session>, OwnedMutexGuard<Inner>)> {
    let mut list = sessions().lock().unwrap();
    list.retain(|s| !s.dead.load(Ordering::SeqCst) && (Arc::strong_count(&s.inner) > 1 || s.inner.try_lock().is_err() || s.used.lock().unwrap().elapsed() < idle_limit(&s.key)));
    let mut best: Option<(Arc<Session>, OwnedMutexGuard<Inner>)> = None;
    for s in list.iter().filter(|s| s.key == key) {
        let Ok(guard) = s.inner.clone().try_lock_owned() else { continue };
        let fits = !guard.sent.is_empty() && guard.sent.len() < prints.len() && prints.starts_with(&guard.sent);
        if fits && best.as_ref().is_none_or(|(_, b)| b.sent.len() < guard.sent.len()) {
            best = Some((s.clone(), guard));
        }
    }
    best
}

/// Evicts any older superseded sessions for the same `key` so stale sessions can never be
/// matched later. Active sessions currently locked by another call are marked dead.
fn evict_superseded(key: &str) {
    let mut list = sessions().lock().unwrap();
    list.retain(|s| {
        if s.key != key {
            return true;
        }
        s.dead.store(true, Ordering::SeqCst);
        s.inner.try_lock().is_err()
    });
}

/// Deterministic session cache key combining base key, system prompt hash, and sorted tool names.
/// Changing the active tool list (e.g. via `enable_tools`) changes this key so Claude CLI starts a
/// fresh session whose MCP `tools/list` immediately exposes the newly unlocked tools.
pub(crate) fn session_key_for(base_key: &str, history: &[Value], tools: &[Value]) -> String {
    let mut names: Vec<&str> = tools.iter().filter_map(|t| t["function"]["name"].as_str()).collect();
    names.sort_unstable();
    let sys_hash = system_hash(history);
    format!("{base_key}|{sys_hash:016x}|{}", names.join(","))
}

fn system_hash(history: &[Value]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for m in history.iter().filter(|m| m["role"] == "system") {
        text_of(&m["content"]).hash(&mut h);
    }
    h.finish()
}

fn has_live_session_for_key(key: &str) -> bool {
    let list = sessions().lock().unwrap();
    list.iter().any(|s| s.key == key && !s.dead.load(Ordering::SeqCst))
}

/// Extra sessions sub-agents may open beyond `MAX_SESSIONS` rather than close a bot's main
/// conversation: the main sessions keep their warm cache while workers and helpers run.
const SUB_AGENT_EXTRA: usize = 6;

/// System prompt hashes of sub-agent conversations (workers and helpers, ADR 0043).
fn sub_agents() -> &'static StdMutex<HashSet<String>> {
    static SUB: OnceLock<StdMutex<HashSet<String>>> = OnceLock::new();
    SUB.get_or_init(Default::default)
}

fn hash_part(key: &str) -> Option<&str> {
    key.split('|').nth(1)
}

fn is_sub_agent(key: &str) -> bool {
    hash_part(key).is_some_and(|h| sub_agents().lock().unwrap().contains(h))
}

/// Marks the conversation with this system prompt as a sub-agent's: its session is closed
/// first when room is needed, and it never closes a main session to make room for itself.
pub fn mark_sub_agent(history: &[Value]) {
    sub_agents().lock().unwrap().insert(format!("{:016x}", system_hash(history)));
}

/// The sub-agent finished: its sessions close now instead of holding a slot for 20 minutes.
pub fn close_sub_agent(history: &[Value]) {
    let hash = format!("{:016x}", system_hash(history));
    sub_agents().lock().unwrap().remove(&hash);
    sessions().lock().unwrap().retain(|s| {
        if hash_part(&s.key) == Some(hash.as_str()) {
            s.dead.store(true, Ordering::SeqCst);
            false
        } else {
            true
        }
    });
}

fn remember(session: Arc<Session>) {
    evict_superseded(&session.key);
    let sub = is_sub_agent(&session.key);
    let mut list = sessions().lock().unwrap();
    while list.len() >= MAX_SESSIONS {
        let oldest = |only_sub: bool| {
            list.iter()
                .enumerate()
                .filter(|(_, s)| s.inner.try_lock().is_ok() && (!only_sub || is_sub_agent(&s.key)))
                .min_by_key(|(_, s)| *s.used.lock().unwrap())
                .map(|(i, _)| i)
        };
        let pick = oldest(true).or_else(|| if sub && list.len() < MAX_SESSIONS + SUB_AGENT_EXTRA { None } else { oldest(false) });
        match pick {
            Some(i) => {
                list.remove(i);
            }
            None => break,
        }
    }
    list.push(session);
}

/// Whether the new part of the history holds an answer this session did not give: another call
/// (without tools, or of another model) replied in between. Claude would not know that it already
/// answered and would answer the old message again.
fn missed(new: &[&Value], pending: &HashMap<String, oneshot::Sender<Value>>) -> bool {
    let mut results = new.iter().filter(|m| m["role"] == "tool").peekable();
    new.iter().skip(1).any(|m| m["role"] == "assistant") || results.peek().is_some() && results.all(|m| !pending.contains_key(m["tool_call_id"].as_str().unwrap_or("")))
}

/// Whether Claude stopped waiting for a tool call and worked on without its result, for example
/// after a timeout of its own. What we hand to that call now would be lost, and with it the
/// owner's new message; Claude would go on with the old one.
fn moved_on(inner: &mut Inner) -> bool {
    while let Ok(line) = inner.lines.try_recv() {
        inner.early.push_back(line);
    }
    let unread: usize = inner.early.iter().filter_map(|l| serde_json::from_str::<Value>(l).ok()).map(|v| results_in(&v)).sum();
    inner.taken + unread > inner.given
}

/// How many tool results a line of Claude's output reports.
fn results_in(v: &Value) -> usize {
    if v["type"] != "user" {
        return 0;
    }
    v["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_result").count()
}

async fn next_line(early: &mut VecDeque<String>, lines: &mut mpsc::UnboundedReceiver<String>) -> Option<String> {
    match early.pop_front() {
        Some(line) => Some(line),
        None => lines.recv().await,
    }
}

/// Hands what is new in the history to Claude: tool results answer the waiting calls, and owner
/// or runtime messages ride along with the last result, or go in as a new message when Claude
/// is not waiting on a tool. Returns whether anything was sent.
async fn feed(inner: &mut Inner, new: &[&Value]) -> Result<bool, ModelError> {
    let mut answers: Vec<(String, Vec<Value>, bool)> = vec![];
    let mut notes: Vec<String> = vec![];
    let mut images: Vec<(String, String)> = vec![];
    for m in new {
        match m["role"].as_str().unwrap_or("") {
            "tool" => {
                let id = m["tool_call_id"].as_str().unwrap_or("");
                if inner.pending.contains_key(id) {
                    answers.push((id.to_string(), vec![json!({"type":"text","text":text_of(&m["content"])})], false));
                }
            }
            "user" => {
                let text = text_of(&m["content"]);
                if !text.trim().is_empty() {
                    notes.push(text);
                }
                images.extend(images_of(&m["content"]));
            }
            _ => {}
        }
    }
    let answered: Vec<String> = answers.iter().map(|(id, _, _)| id.clone()).collect();
    let skipped: Vec<String> = inner.pending.keys().filter(|id| !answered.contains(id)).cloned().collect();
    for id in skipped {
        answers.push((id, vec![json!({"type":"text","text":NOT_RUN})], true));
    }
    if let Some((_, content, _)) = answers.last_mut() {
        if !notes.is_empty() {
            content.push(json!({"type":"text","text":format!("[New message while you worked]\n{}", notes.join("\n\n"))}));
        }
        content.extend(images.iter().map(|(media, data)| json!({"type":"image","data":data,"mimeType":media})));
    }
    if !answers.is_empty() {
        for (id, content, error) in answers {
            if let Some(reply) = inner.pending.remove(&id) {
                inner.given += 1;
                let _ = reply.send(json!({"content":content,"isError":error}));
            }
        }
        return Ok(true);
    }
    if notes.is_empty() && images.is_empty() {
        return Ok(false);
    }
    let mut blocks = vec![json!({"type":"text","text":notes.join("\n\n")})];
    blocks.extend(images.iter().map(anthropic_image));
    let line = inner.cli.user_line(blocks);
    inner.stdin.write_all(line.as_bytes()).await.map_err(|_| interrupted(&format!("{} stopped reading", inner.cli.name())))?;
    Ok(true)
}

fn proposal(text: &str, calls: Vec<Value>, usage: &TurnUsageTracker) -> Value {
    json!({"role":"assistant","content":text.trim(),"tool_calls":calls,"_zev_cached":usage.cached,"_zev_context":usage.context})
}

/// Extracts (total_input, cache_read, output) from an Anthropic/Claude CLI usage JSON object.
pub(crate) fn extract_usage(u: &Value) -> (u64, u64, u64) {
    let read = u["cache_read_input_tokens"].as_u64().unwrap_or(0);
    let create = u["cache_creation_input_tokens"].as_u64().unwrap_or(0);
    let inp = u["input_tokens"].as_u64().unwrap_or(0) + read + create;
    let out = u["output_tokens"].as_u64().unwrap_or(0);
    (inp, read, out)
}

/// Extracts (total_input, cache_read, output) from a Claude CLI result event,
/// reading v["usage"] first and falling back to summing v["modelUsage"].
pub(crate) fn extract_result_usage(v: &Value) -> (u64, u64, u64) {
    let direct = extract_usage(&v["usage"]);
    if direct.0 > 0 || direct.2 > 0 {
        return direct;
    }
    let Some(map) = v["modelUsage"].as_object() else {
        return (0, 0, 0);
    };
    let mut inp = 0u64;
    let mut read = 0u64;
    let mut out = 0u64;
    for entry in map.values() {
        let r = entry["cacheReadInputTokens"].as_u64().or_else(|| entry["cache_read_input_tokens"].as_u64()).unwrap_or(0);
        let c = entry["cacheCreationInputTokens"].as_u64().or_else(|| entry["cache_creation_input_tokens"].as_u64()).unwrap_or(0);
        let i = entry["inputTokens"].as_u64().or_else(|| entry["input_tokens"].as_u64()).unwrap_or(0);
        let o = entry["outputTokens"].as_u64().or_else(|| entry["output_tokens"].as_u64()).unwrap_or(0);
        read += r;
        inp += i + r + c;
        out += o;
    }
    (inp, read, out)
}

#[derive(Default)]
struct TurnUsageTracker {
    turn_input: u64,
    turn_output: u64,
    cached: u64,
    current_msg_id: Option<String>,
    /// Messages already counted. One message with several calls comes back over several rounds.
    input_ids: HashSet<String>,
    /// Output counted per message so far: it starts at a token or two and grows to its real size.
    output_ids: HashMap<String, u64>,
    /// Tokens in the newest message's whole context.
    context: u64,
    /// Whether this turn's input and output were counted from its messages: the turn's result
    /// repeats their sum.
    seen_input: bool,
    seen_output: bool,
}

impl TurnUsageTracker {
    /// A new round of the same session: its own sums, the same memory of what was counted.
    fn begin_round(&mut self) {
        (self.turn_input, self.turn_output, self.cached) = (0, 0, 0);
    }

    fn record_usage(&mut self, msg_id: Option<&str>, u: &Value, emit: &mut impl FnMut(AgentEvent)) {
        let (inp, read, out) = extract_usage(u);
        self.apply(msg_id, inp, read, out, emit);
    }

    fn apply(&mut self, msg_id: Option<&str>, inp: u64, read: u64, out: u64, emit: &mut impl FnMut(AgentEvent)) {
        let mut emit_in = 0u64;
        let mut emit_out = 0u64;
        if inp > 0 {
            self.seen_input = true;
            self.context = inp;
            let already = msg_id.is_some_and(|id| self.input_ids.contains(id));
            if !already {
                if let Some(id) = msg_id {
                    self.input_ids.insert(id.to_string());
                }
                self.turn_input += inp;
                self.cached += read;
                emit_in = inp;
            }
        }
        if out > 0 {
            self.seen_output = true;
            let before = msg_id.and_then(|id| self.output_ids.get(id).copied()).unwrap_or(0);
            if out > before {
                if let Some(id) = msg_id {
                    self.output_ids.insert(id.to_string(), out);
                }
                emit_out = out - before;
                self.turn_output += emit_out;
            }
        }
        if emit_in > 0 || emit_out > 0 {
            emit(AgentEvent::Tokens { input: emit_in, output: emit_out });
        }
    }

    fn record_event(&mut self, v: &Value, emit: &mut impl FnMut(AgentEvent)) {
        match v["type"].as_str().unwrap_or("") {
            "stream_event" => {
                let ev = &v["event"];
                match ev["type"].as_str().unwrap_or("") {
                    "message_start" => {
                        let id = ev["message"]["id"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
                        if id.is_some() {
                            self.current_msg_id = id;
                        }
                        let id_ref = self.current_msg_id.clone();
                        self.record_usage(id_ref.as_deref(), &ev["message"]["usage"], emit);
                    }
                    "message_delta" => {
                        let id_ref = self.current_msg_id.clone();
                        self.record_usage(id_ref.as_deref(), &ev["usage"], emit);
                    }
                    _ => {}
                }
            }
            "assistant" => {
                let id = v["message"]["id"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
                if id.is_some() {
                    self.current_msg_id = id;
                }
                let id_ref = self.current_msg_id.clone();
                self.record_usage(id_ref.as_deref(), &v["message"]["usage"], emit);
            }
            "result" => {
                for (model, u) in v["modelUsage"].as_object().into_iter().flatten() {
                    crate::room::learn(model, u["contextWindow"].as_u64().unwrap_or(0));
                }
                let (inp, read, out) = extract_result_usage(v);
                // The turn is over; Antigravity numbers its next steps from the start again.
                self.input_ids.clear();
                self.output_ids.clear();
                let (seen_in, seen_out) = (std::mem::take(&mut self.seen_input), std::mem::take(&mut self.seen_output));
                let (fill_in, fill_read) = if seen_in { (0, 0) } else { (inp, read) };
                let fill_out = if seen_out { 0 } else { out };
                if fill_in > 0 || fill_out > 0 {
                    self.turn_input += fill_in;
                    self.cached += fill_read;
                    self.turn_output += fill_out;
                    emit(AgentEvent::Tokens { input: fill_in, output: fill_out });
                }
            }
            _ => {}
        }
    }
}

/// Reads Claude until it asks for tools (one proposal) or ends its turn (the reply).
async fn drive(
    inner: &mut Inner,
    tools: &[Value],
    inspect: &(dyn Fn(&Value) -> Option<ModelError> + Sync),
    emit: &mut (impl FnMut(AgentEvent) + Send),
) -> Result<Value, ModelError> {
    let mut text = String::new();
    let mut batch: Vec<Value> = vec![];
    let mut window: Option<tokio::time::Instant> = None;
    inner.usage.begin_round();
    // Claude is still writing the message these calls belong to, and how many `task` calls it has.
    let (mut open, mut tasks) = (false, 0usize);
    let task_name = format!("mcp__{SERVER}__task");
    let who = inner.cli.name();
    loop {
        let close = window.unwrap_or_else(|| tokio::time::Instant::now() + SILENCE);
        tokio::select! {
            line = next_line(&mut inner.early, &mut inner.lines) => {
                let Some(line) = line else {
                    let why = inner.stderr.lock().unwrap().lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").chars().take(200).collect::<String>();
                    return Err(interrupted(&format!("the {who} session ended{}", if why.is_empty() { String::new() } else { format!(" ({why})") })));
                };
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                if let Some(e) = inspect(&v) {
                    return Err(e);
                }
                inner.usage.record_event(&v, emit);
                inner.taken += results_in(&v);
                match v["type"].as_str().unwrap_or("") {
                    "system" if v["subtype"] == "init" => {
                        let ours = v["mcp_servers"].as_array().into_iter().flatten().find(|s| s["name"] == SERVER);
                        if ours.is_some_and(|s| s["status"] != "connected") {
                            return Err(format!("{who} could not reach ZevBot's tools").into());
                        }
                    }
                    "stream_event" => {
                        let ev = &v["event"];
                        match ev["type"].as_str().unwrap_or("") {
                            "message_start" => open = true,
                            "message_stop" => {
                                open = false;
                                if window.is_some() {
                                    let late = if tasks > batch.len() { LATE_CALLS } else { BATCH };
                                    window = Some(tokio::time::Instant::now() + late);
                                }
                            }
                            "content_block_start" if ev["content_block"]["type"] == "tool_use" => {
                                let name = ev["content_block"]["name"].as_str().unwrap_or("");
                                tasks += (name == task_name) as usize;
                                emit(AgentEvent::ToolCallStarted(name.trim_start_matches(&format!("mcp__{SERVER}__")).to_string()));
                            }
                            "content_block_delta" if ev["delta"]["type"] == "text_delta" => {
                                emit(AgentEvent::TextDelta(ev["delta"]["text"].as_str().unwrap_or("").to_string()));
                            }
                            _ => {}
                        }
                    }
                    "assistant" => {
                        for block in v["message"]["content"].as_array().into_iter().flatten() {
                            if block["type"] == "text" && let Some(t) = block["text"].as_str().filter(|t| !t.trim().is_empty()) {
                                if !text.is_empty() {
                                    text.push_str("\n\n");
                                }
                                text.push_str(t);
                            }
                        }
                    }
                    "result" => {
                        if v["is_error"] == true {
                            let why = v["result"].as_str().unwrap_or("").chars().take(200).collect::<String>();
                            return Err(format!("{who} request failed. Check the account, model and usage. {why}").trim().to_string().into());
                        }
                        if text.trim().is_empty() {
                            text = v["result"].as_str().unwrap_or("").to_string();
                        }
                        if text.trim().is_empty() && batch.is_empty() {
                            return Err(format!("{}: {who} ended its turn without a reply", super::EMPTY_REPLY).into());
                        }
                        return Ok(proposal(&text, batch, &inner.usage));
                    }
                    _ => {}
                }
            }
            call = inner.calls.recv() => {
                let Some(call) = call else { return Err(interrupted("ZevBot's tools closed")) };
                // A tool of a pack that is not loaded is still a tool: the bot may use it at once.
                let known = tools.iter().any(|t| t["function"]["name"] == call.name.as_str()) || (!tools.is_empty() && crate::broker::in_a_pack(&call.name));
                if !known || !call.arguments.is_object() {
                    inner.given += 1;
                    let _ = call.reply.send(json!({"content":[{"type":"text","text":"Unknown tool or invalid arguments."}],"isError":true}));
                    continue;
                }
                batch.push(json!({"id":call.id,"type":"function","function":{"name":call.name,"arguments":call.arguments.to_string()}}));
                inner.pending.insert(call.id, call.reply);
                window.get_or_insert_with(|| tokio::time::Instant::now() + BATCH);
            }
            _ = tokio::time::sleep_until(close) => {
                if window.is_some() {
                    let starts = batch.iter().all(|c| c["function"]["name"] == "task");
                    if open && starts {
                        // More sub-agents may follow in this same message: they start together.
                        window = Some(tokio::time::Instant::now() + BATCH);
                        continue;
                    }
                    let more = starts && tasks > batch.len();
                    let mut reply = proposal(&text, batch, &inner.usage);
                    if more {
                        reply["_zev_more"] = json!(true);
                    }
                    return Ok(reply);
                }
                return Err(interrupted(&format!("{who} stopped responding")));
            }
        }
    }
}

/// One round: continue the run's session or start one, then read until the next proposal.
#[allow(clippy::too_many_arguments)]
pub async fn completion(
    base: &Path,
    key: &str,
    history: &[Value],
    tools: &[Value],
    inspect: &(dyn Fn(&Value) -> Option<ModelError> + Sync),
    spawn: &(dyn Fn(&Path) -> Result<Command, String> + Sync),
    emit: &mut (impl FnMut(AgentEvent) + Send),
) -> Result<Value, ModelError> {
    let key = session_key_for(key, history, tools);
    let messages: Vec<&Value> = history.iter().filter(|m| m["role"] != "system").collect();
    let prints: Vec<u64> = messages.iter().filter_map(|m| fingerprint(m)).collect();
    let live = continuing(&key, &prints).map(|(session, mut inner)| {
        let moved = moved_on(&mut inner);
        (session, inner, moved)
    });
    let (session, mut inner) = match live {
        Some((session, inner, _)) if missed(&messages[inner.sent.len()..], &inner.pending) => {
            session.dead.store(true, Ordering::SeqCst);
            drop(inner);
            eprintln!("claude_session: key={key} session_reused=false reason=missed_reply");
            fresh(base, &key, history, tools, &messages, spawn).await?
        }
        Some((session, inner, true)) => {
            session.dead.store(true, Ordering::SeqCst);
            drop(inner);
            eprintln!("claude_session: key={key} session_reused=false reason=moved_on");
            fresh(base, &key, history, tools, &messages, spawn).await?
        }
        Some((session, mut inner, false)) => {
            let from = inner.sent.len();
            if feed(&mut inner, &messages[from..]).await? {
                eprintln!("claude_session: key={key} session_reused=true sent={from} new={}", prints.len());
                (session, inner)
            } else {
                // Nothing new for Claude: begin again rather than wait on a silent session.
                session.dead.store(true, Ordering::SeqCst);
                drop(inner);
                eprintln!("claude_session: key={key} session_reused=false reason=empty_feed");
                fresh(base, &key, history, tools, &messages, spawn).await?
            }
        }
        None => {
            let reason = if has_live_session_for_key(&key) { "history_diverged" } else { "no_session" };
            eprintln!("claude_session: key={key} session_reused=false reason={reason}");
            fresh(base, &key, history, tools, &messages, spawn).await?
        }
    };
    inner.sent = prints;
    *session.used.lock().unwrap() = Instant::now();
    let result = drive(&mut inner, tools, inspect, emit).await;
    if result.as_ref().is_err_and(|e| !e.limited) {
        session.dead.store(true, Ordering::SeqCst);
    }
    *session.used.lock().unwrap() = Instant::now();
    if tools.is_empty() {
        // A short question on the side: nothing continues it.
        session.dead.store(true, Ordering::SeqCst);
        sessions().lock().unwrap().retain(|s| !Arc::ptr_eq(s, &session));
    }
    result
}

async fn fresh(
    base: &Path,
    key: &str,
    history: &[Value],
    tools: &[Value],
    messages: &[&Value],
    spawn: &(dyn Fn(&Path) -> Result<Command, String> + Sync),
) -> Result<(Arc<Session>, OwnedMutexGuard<Inner>), ModelError> {
    if let Some((session, mut inner)) = prepared(key)
        && inner.stdin.write_all(Cli::of(key).user_line(opening(messages)).as_bytes()).await.is_ok()
    {
        eprintln!("claude_session: key={key} prepared=true");
        return Ok((session, inner));
    }
    let session = start(base, key, &system_text(history), tools, spawn).await?;
    let mut inner = session.inner.clone().lock_owned().await;
    inner
        .stdin
        .write_all(Cli::of(key).user_line(opening(messages)).as_bytes())
        .await
        .map_err(|_| interrupted(&format!("{} did not take the request", Cli::of(key).name())))?;
    remember(session.clone());
    Ok((session, inner))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sub_agent_marks_follow_the_system_prompt() {
        let worker = vec![json!({"role":"system","content":"worker a1b2"}), json!({"role":"user","content":"go"})];
        let main = vec![json!({"role":"system","content":"main bot"})];
        let key = session_key_for("claude/x", &worker, &[]);
        assert!(!is_sub_agent(&key));
        mark_sub_agent(&worker);
        assert!(is_sub_agent(&key));
        assert!(!is_sub_agent(&session_key_for("claude/x", &main, &[])));
        close_sub_agent(&worker);
        assert!(!is_sub_agent(&key));
    }

    #[test]
    fn output_is_counted_as_it_grows_and_the_mark_stays_out_of_the_prompt() {
        let mut t = TurnUsageTracker::default();
        let mut out = 0;
        let mut on = |e: AgentEvent| if let AgentEvent::Tokens { output, .. } = e { out += output };
        for n in [2u64, 2, 900, 900] {
            t.record_event(&json!({"type":"assistant","message":{"id":"m1","usage":{"input_tokens":5,"output_tokens":n}}}), &mut on);
        }
        t.record_event(&json!({"type":"assistant","message":{"id":"m2","usage":{"input_tokens":5,"output_tokens":30}}}), &mut on);
        assert_eq!(out, 930);
        assert_eq!(without_mark(&marked("prompt", "a1b2")), "prompt");
        assert_eq!(without_mark("prompt"), "prompt");
    }

    /// A stand-in for `claude -p` that speaks the same stream-json and calls the MCP tool.
    const FAKE: &str = r#"
import json, socket, sys
args = sys.argv[1:]
cfg = json.loads(args[args.index('--mcp-config') + 1])
path = cfg['mcpServers']['zev']['args'][0]
s = socket.socket(socket.AF_UNIX); s.connect(path); f = s.makefile('rw')
def rpc(i, method, params):
    f.write(json.dumps({'jsonrpc':'2.0','id':i,'method':method,'params':params}) + '\n'); f.flush()
    return json.loads(f.readline())
rpc(1, 'initialize', {'protocolVersion':'2025-06-18'})
tools = [t['name'] for t in rpc(2, 'tools/list', {})['result']['tools']]
def out(v): print(json.dumps(v), flush=True)
out({'type':'system','subtype':'init','mcp_servers':[{'name':'zev','status':'connected'}]})
n = 3
for line in sys.stdin:
    msg = json.loads(line)['message']['content']
    said = ' '.join(b.get('text','') for b in msg if b['type'] == 'text')
    if 'run it' in said:
        out({'type':'assistant','message':{'content':[{'type':'text','text':'Checking.'}]}})
        r = rpc(n, 'tools/call', {'name':'shell','arguments':{'command':'echo hi'}}); n += 1
        got = ' | '.join(c.get('text','') for c in r['result']['content'])
        out({'type':'assistant','message':{'content':[{'type':'text','text':'Got: ' + got + ' tools=' + ','.join(tools)}]}})
    else:
        out({'type':'assistant','message':{'content':[{'type':'text','text':'Heard: ' + said[-40:]}]}})
    out({'type':'result','is_error':False,'result':''})
"#;

    fn python() -> bool {
        std::process::Command::new("python3").arg("--version").output().is_ok_and(|o| o.status.success())
    }

    #[tokio::test]
    async fn a_session_turns_tool_calls_into_proposals_and_continues() {
        if !python() {
            return;
        }
        let base = std::env::temp_dir().join(format!("zev-claude-session-{}", crate::short_id()));
        std::fs::create_dir_all(&base).unwrap();
        let script = base.join("fake.py");
        std::fs::write(&script, FAKE).unwrap();
        let spawn = |dir: &Path| -> Result<Command, String> {
            let mut c = Command::new("python3");
            let config = json!({"mcpServers":{"zev":{"command":"unused","args":[dir.join("mcp.sock")]}}}).to_string();
            c.arg(&script).args(["--mcp-config", &config]);
            Ok(c)
        };
        let tools = vec![json!({"type":"function","function":{"name":"shell","description":"Run","parameters":{"type":"object"}}})];
        let inspect = |_: &Value| None;
        let mut events = vec![];
        let mut history = vec![
            json!({"role":"system","content":"You are Zev."}),
            json!({"role":"user","content":"Please run it"}),
        ];
        let first = completion(&base, "claude/test", &history, &tools, &inspect, &spawn, &mut |e| events.push(e)).await.unwrap();
        assert_eq!(first["content"], "Checking.");
        let call = first["tool_calls"][0].clone();
        assert_eq!(call["function"]["name"], "shell");
        assert_eq!(call["function"]["arguments"], "{\"command\":\"echo hi\"}");
        history.push(first.clone());
        history.push(json!({"role":"tool","tool_call_id":call["id"],"content":"Exit: 0\nhi"}));
        history.push(json!({"role":"user","content":"[Runtime note] keep going"}));
        let second = completion(&base, "claude/test", &history, &tools, &inspect, &spawn, &mut |_| {}).await.unwrap();
        let said = second["content"].as_str().unwrap();
        assert!(said.starts_with("Got: Exit: 0\nhi | [New message while you worked]\n[Runtime note] keep going"), "{said}");
        assert!(said.ends_with("tools=shell"), "{said}");
        assert!(second["tool_calls"].as_array().unwrap().is_empty());
        // The same session takes the owner's next message as a new turn.
        history.push(second);
        history.push(json!({"role":"user","content":"thanks"}));
        let third = completion(&base, "claude/test", &history, &tools, &inspect, &spawn, &mut |_| {}).await.unwrap();
        assert_eq!(third["content"], "Heard: thanks");
        assert_eq!(sessions().lock().unwrap().iter().filter(|s| s.key.starts_with("claude/test|")).count(), 1);
        // An answer given outside the session (a last round without tools): Claude hears of it
        // with the owner's next message, which is not hidden in a tool result.
        history.push(json!({"role":"assistant","content":"Welcome."}));
        history.push(json!({"role":"user","content":"Please run it"}));
        let asked = completion(&base, "claude/test", &history, &tools, &inspect, &spawn, &mut |_| {}).await.unwrap();
        history.push(asked.clone());
        history.push(json!({"role":"tool","tool_call_id":asked["tool_calls"][0]["id"],"content":"Exit: 0"}));
        history.push(json!({"role":"assistant","content":"The first answer"}));
        history.push(json!({"role":"user","content":"a second, other request"}));
        let request: Vec<&Value> = history.iter().filter(|m| m["role"] != "system").collect();
        let opened = opening(&request)[0]["text"].as_str().unwrap().to_string();
        assert!(opened.contains("<you>\nThe first answer\n</you>") && opened.ends_with("The current message:\n\na second, other request"));
        // The stand-in runs its tool when the context names the first request, so it began again.
        let next = completion(&base, "claude/test", &history, &tools, &inspect, &spawn, &mut |_| {}).await.unwrap();
        assert_eq!(next["content"], "Checking.", "a new session with the whole context, not the old one's tool result");
        // A history that does not extend the session's starts a fresh one with the context.
        let other = vec![json!({"role":"system","content":"s"}), json!({"role":"user","content":"a"}), json!({"role":"assistant","content":"b"}), json!({"role":"user","content":"c"})];
        let fresh = completion(&base, "claude/test", &other, &tools, &inspect, &spawn, &mut |_| {}).await.unwrap();
        assert!(fresh["content"].as_str().unwrap().starts_with("Heard: "), "{fresh}");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A stand-in for `agy` in headless mode: its own stream format, tools over MCP.
    const FAKE_AGY: &str = r#"
import json, socket, sys
args = sys.argv[1:]
root = args[0]
assert args[args.index('--agent') + 1] == 'zevbot' and args[args.index('--model') + 1] == 'gemini-test'
servers = json.load(open(root + '/mcp_config.json'))['mcpServers']
f = None
if 'zev' in servers:
    s = socket.socket(socket.AF_UNIX); s.connect(servers['zev']['args'][0]); f = s.makefile('rw')
def out(v): print(json.dumps(v), flush=True)
def step(i, state, kind, **more): out({'event':'step_update','step_update':dict(step_index=i, state=state, step_type=kind, **more)})
out({'event':'init','conversation_id':'c','init':{}})
i = 0
for line in sys.stdin:
    m = json.loads(line); assert m['event'] == 'user'
    said = m['message']['content']; i += 10; answer = 'Heard: ' + said[-30:]
    if 'over the limit' in said:
        out({'event':'result','result':{'status':'ERROR','response':'','error':'RESOURCE_EXHAUSTED: quota reached'}}); continue
    if 'run it' in said and f:
        step(i, 'DONE', 'agent_response', text_delta='Checking.', usage={'input_tokens':10,'output_tokens':2,'cache_read_tokens':30})
        step(i + 1, 'ACTIVE', 'tool', tool_name='mcp_zev_shell')
        f.write(json.dumps({'jsonrpc':'2.0','id':i,'method':'tools/call','params':{'name':'shell','arguments':{'command':'echo hi'}}}) + '\n'); f.flush()
        got = json.loads(f.readline())['result']['content']
        step(i + 1, 'DONE', 'tool', tool_name='mcp_zev_shell')
        answer = 'Got: ' + ' | '.join(c.get('text', '') for c in got)
    step(i + 2, 'ACTIVE', 'agent_response', text_delta=answer)
    step(i + 2, 'DONE', 'agent_response', usage={'input_tokens':1,'output_tokens':1})
    out({'event':'result','result':{'status':'SUCCESS','response':answer,'usage':{'input_tokens':999}}})
"#;

    #[tokio::test]
    async fn antigravity_works_with_the_same_tools_and_goes_on() {
        if !python() {
            return;
        }
        // A short folder: macOS allows a socket path of 104 bytes only.
        let base = std::env::temp_dir().join(format!("agy-{}", crate::short_id()));
        std::fs::create_dir_all(&base).unwrap();
        let script = base.join("agy.py");
        std::fs::write(&script, FAKE_AGY).unwrap();
        let tools = vec![json!({"type":"function","function":{"name":"shell","description":"Run","parameters":{"type":"object"}}})];
        let key = format!("antigravity/{}", crate::short_id());
        let (mut events, inspect) = (vec![], |v: &Value| (v["error"]["code"] == "usage_limit_exceeded").then(|| ModelError { limited: true, ..ModelError::default() }));
        let start = |tools: Vec<Value>| {
            let script = script.clone();
            move |dir: &Path| -> Result<Command, String> {
                super::super::antigravity::write_session(dir, ("unused", dir.join("mcp.sock").to_str().unwrap()), &tools)?;
                let mut c = Command::new("python3");
                c.arg(&script).arg(dir).args(super::super::antigravity::args("gemini-test", "s.json"));
                Ok(c)
            }
        };
        let spawn = start(tools.clone());
        let mut history = vec![json!({"role":"system","content":"You are Writer."}), json!({"role":"user","content":"Please run it"})];
        let first = completion(&base, &key, &history, &tools, &inspect, &spawn, &mut |e| events.push(e)).await.unwrap();
        assert_eq!((&first["content"], &first["_zev_cached"]), (&json!("Checking."), &json!(30)));
        assert_eq!(first["tool_calls"][0]["function"]["name"], "shell");
        assert!(events.iter().any(|e| matches!(e, AgentEvent::TextDelta(t) if t == "Checking.")));
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Tokens { input: 40, output: 2 })));
        let id = first["tool_calls"][0]["id"].clone();
        history.push(first);
        history.push(json!({"role":"tool","tool_call_id":id,"content":"hi"}));
        let second = completion(&base, &key, &history, &tools, &inspect, &spawn, &mut |_| {}).await.unwrap();
        assert_eq!(second["content"], "Got: hi");
        history.push(second);
        history.push(json!({"role":"user","content":"thanks"}));
        let third = completion(&base, &key, &history, &tools, &inspect, &spawn, &mut |_| {}).await.unwrap();
        assert_eq!(third["content"], "Heard: thanks", "the same conversation went on");
        history.push(third);
        history.push(json!({"role":"user","content":"over the limit"}));
        assert!(completion(&base, &key, &history, &tools, &inspect, &spawn, &mut |_| {}).await.unwrap_err().limited);
        // A question without tools leaves no program behind.
        let ask = vec![json!({"role":"user","content":"a title"})];
        let side = completion(&base, &format!("{key}-side"), &ask, &[], &inspect, &start(vec![]), &mut |_| {}).await.unwrap();
        assert_eq!(side["content"], "Heard: a title");
        assert!(!sessions().lock().unwrap().iter().any(|s| s.key.starts_with(&format!("{key}-side"))));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Claude gives the first call up by itself, works on, and asks for another tool.
    const GIVES_UP: &str = r#"
import json, socket, sys
args = sys.argv[1:]
cfg = json.loads(args[args.index('--mcp-config') + 1])
s = socket.socket(socket.AF_UNIX); s.connect(cfg['mcpServers']['zev']['args'][0]); f = s.makefile('rw')
def out(v): print(json.dumps(v), flush=True)
def call(i):
    f.write(json.dumps({'jsonrpc':'2.0','id':i,'method':'tools/call','params':{'name':'shell','arguments':{'n':i}}}) + '\n'); f.flush()
def took(text): out({'type':'user','message':{'content':[{'type':'tool_result','content':text}]}})
for line in sys.stdin:
    said = ' '.join(b.get('text','') for b in json.loads(line)['message']['content'])
    if 'new request' in said:
        out({'type':'result','is_error':False,'result':'About the new request'}); continue
    out({'type':'assistant','message':{'content':[{'type':'text','text':'Started.'}]}})
    call(1)
    if 'patient' in said:
        got = json.loads(f.readline())['result']['content']; took('ok')
        out({'type':'result','is_error':False,'result':'Same session: ' + got[-1]['text']}); continue
    import time; time.sleep(.6)
    took('timed out')
    call(2)
    f.readline(); f.readline()
    out({'type':'result','is_error':False,'result':'About the old request'})
"#;

    #[tokio::test]
    async fn a_new_message_is_not_lost_when_claude_gave_its_tool_call_up() {
        if !python() {
            return;
        }
        let base = std::env::temp_dir().join(format!("zev-claude-moved-{}", crate::short_id()));
        std::fs::create_dir_all(&base).unwrap();
        let script = base.join("gives_up.py");
        std::fs::write(&script, GIVES_UP).unwrap();
        let spawn = |dir: &Path| -> Result<Command, String> {
            let mut c = Command::new("python3");
            let config = json!({"mcpServers":{"zev":{"command":"unused","args":[dir.join("mcp.sock")]}}}).to_string();
            c.arg(&script).args(["--mcp-config", &config]);
            Ok(c)
        };
        let tools = vec![json!({"type":"function","function":{"name":"shell","description":"Run","parameters":{"type":"object"}}})];
        let inspect = |_: &Value| None;
        for (request, answer) in [("old request", "About the new request"), ("patient request", "Same session: [New message while you worked]\na new request")] {
            let tag = format!("claude/moved-{}", crate::short_id());
            let mut history = vec![json!({"role":"system","content":"You are Zev."}), json!({"role":"user","content":request})];
            let first = completion(&base, &tag, &history, &tools, &inspect, &spawn, &mut |_| {}).await.unwrap();
            let id = first["tool_calls"][0]["id"].clone();
            history.push(first);
            history.push(json!({"role":"tool","tool_call_id":id,"content":"{\"started\":true}"}));
            history.push(json!({"role":"user","content":"a new request"}));
            tokio::time::sleep(Duration::from_millis(1200)).await;
            let next = completion(&base, &tag, &history, &tools, &inspect, &spawn, &mut |_| {}).await.unwrap();
            assert_eq!(next["content"], answer, "{next}");
            assert!(next["tool_calls"].as_array().unwrap().is_empty(), "no call of the old work: {next}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Claude writes a line, then two `task` calls a while apart in the same message.
    const TWO: &str = r#"
import json, socket, sys, time
args = sys.argv[1:]
cfg = json.loads(args[args.index('--mcp-config') + 1])
s = socket.socket(socket.AF_UNIX); s.connect(cfg['mcpServers']['zev']['args'][0]); f = s.makefile('rw')
open(args[0], 'a').write('started\n')
def out(v): print(json.dumps(v), flush=True)
def ev(v): out({'type':'stream_event','event':v})
def call(i, title):
    f.write(json.dumps({'jsonrpc':'2.0','id':i,'method':'tools/call','params':{'name':'task','arguments':{'title':title}}}) + '\n'); f.flush()
for line in sys.stdin:
    ev({'type':'message_start','message':{'id':'m'}})
    ev({'type':'content_block_delta','delta':{'type':'text_delta','text':'Dono shuru.'}})
    out({'type':'assistant','message':{'content':[{'type':'text','text':'Dono shuru.'}]}})
    for i, title in [(1, 'one'), (2, 'two')]:
        ev({'type':'content_block_start','content_block':{'type':'tool_use','name':'mcp__zev__task'}})
        time.sleep(.6)
        call(i, title)
    ev({'type':'message_stop'})
    f.readline(); f.readline()
    out({'type':'result','is_error':False,'result':'Bas.'})
"#;

    #[tokio::test]
    async fn a_prepared_session_answers_first_and_sub_agents_start_together() {
        if !python() {
            return;
        }
        let base = std::env::temp_dir().join(format!("zev-claude-ready-{}", crate::short_id()));
        std::fs::create_dir_all(&base).unwrap();
        let (script, log) = (base.join("two.py"), base.join("log"));
        std::fs::write(&script, TWO).unwrap();
        let spawn = |dir: &Path| -> Result<Command, String> {
            let mut c = Command::new("python3");
            let config = json!({"mcpServers":{"zev":{"command":"unused","args":[dir.join("mcp.sock")]}}}).to_string();
            c.arg(&script).arg(&log).args(["--mcp-config", &config]);
            Ok(c)
        };
        let tools = vec![json!({"type":"function","function":{"name":"task","description":"t","parameters":{"type":"object"}}})];
        let tag = format!("claude/ready-{}", crate::short_id());
        let mut history = vec![json!({"role":"system","content":format!("talk {tag}")})];
        prepare(&base, &tag, &history, &tools, &spawn).await.unwrap();
        prepare(&base, &tag, &history, &tools, &spawn).await.unwrap();
        history.push(json!({"role":"user","content":"do kaam"}));
        let mut events = vec![];
        let first = completion(&base, &tag, &history, &tools, &|_: &Value| None, &spawn, &mut |e| events.push(e)).await.unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "started\n", "one process served it all");
        assert_eq!(first["tool_calls"].as_array().unwrap().len(), 2, "{first}");
        assert!(first["_zev_more"].is_null());
        assert!(matches!(&events[..2], [AgentEvent::TextDelta(t), AgentEvent::ToolCallStarted(n)] if t == "Dono shuru." && n == "task"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_fresh_session_carries_the_history_and_ends_with_the_request() {
        let a = json!({"role":"user","content":"fix the bug"});
        let b = json!({"role":"assistant","content":"Looking.","tool_calls":[{"id":"1","function":{"name":"shell","arguments":"{\"command\":\"ls\"}"}}]});
        let c = json!({"role":"tool","tool_call_id":"1","content":"a.rs"});
        let blocks = opening(&[&a, &b, &c]);
        let text = blocks[0]["text"].as_str().unwrap();
        assert!(text.contains("<message>\nfix the bug\n</message>"));
        assert!(text.contains("<tool_call name=\"shell\">{\"command\":\"ls\"}</tool_call>"));
        assert!(text.contains("<tool_result>\na.rs\n</tool_result>"));
        assert!(text.ends_with("call the tools again where you need them."));
        let only = opening(&[&a]);
        assert_eq!(only, vec![json!({"type":"text","text":"fix the bug"})]);
    }

    #[test]
    fn pruned_images_do_not_break_continuation() {
        let before = json!({"role":"user","content":[{"type":"text","text":"see"},{"type":"image_url","image_url":{"url":"data:image/png;base64,AA=="}}]});
        let after = json!({"role":"user","content":[{"type":"text","text":"see"},{"type":"text","text":PRUNED}]});
        assert_eq!(fingerprint(&before), fingerprint(&after));
        assert_eq!(fingerprint(&json!({"role":"system","content":"x"})), None);
    }

    #[tokio::test]
    async fn fresh_evicts_superseded_session_for_same_key() {
        if !python() {
            return;
        }
        let base = std::env::temp_dir().join(format!("zev-claude-evict-{}", crate::short_id()));
        std::fs::create_dir_all(&base).unwrap();
        let script = base.join("fake.py");
        std::fs::write(&script, FAKE).unwrap();
        let spawn = |dir: &Path| -> Result<Command, String> {
            let mut c = Command::new("python3");
            let config = json!({"mcpServers":{"zev":{"command":"unused","args":[dir.join("mcp.sock")]}}}).to_string();
            c.arg(&script).args(["--mcp-config", &config]);
            Ok(c)
        };
        let tools = vec![json!({"type":"function","function":{"name":"shell","description":"Run","parameters":{"type":"object"}}})];
        let inspect = |_: &Value| None;
        let tag = format!("claude/evict-{}", crate::short_id());
        let h1 = vec![
            json!({"role":"system","content":"Same bot prompt"}),
            json!({"role":"user","content":"first message"}),
        ];
        let _ = completion(&base, &tag, &h1, &tools, &inspect, &spawn, &mut |_| {}).await.unwrap();
        assert_eq!(sessions().lock().unwrap().iter().filter(|s| s.key.starts_with(&format!("{tag}|"))).count(), 1);
        // Diverged history with the SAME key + system prompt must evict the superseded session.
        let h2 = vec![
            json!({"role":"system","content":"Same bot prompt"}),
            json!({"role":"user","content":"compacted replacement"}),
        ];
        let _ = completion(&base, &tag, &h2, &tools, &inspect, &spawn, &mut |_| {}).await.unwrap();
        assert_eq!(sessions().lock().unwrap().iter().filter(|s| s.key.starts_with(&format!("{tag}|"))).count(), 1);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn expanding_tools_mid_run_refreshes_session_with_new_mcp_tools() {
        if !python() {
            return;
        }
        let base = std::env::temp_dir().join(format!("zev-claude-expand-{}", crate::short_id()));
        std::fs::create_dir_all(&base).unwrap();
        let script = base.join("fake.py");
        std::fs::write(&script, FAKE).unwrap();
        let spawn = |dir: &Path| -> Result<Command, String> {
            let mut c = Command::new("python3");
            let config = json!({"mcpServers":{"zev":{"command":"unused","args":[dir.join("mcp.sock")]}}}).to_string();
            c.arg(&script).args(["--mcp-config", &config]);
            Ok(c)
        };
        let mut tools = vec![json!({"type":"function","function":{"name":"shell","description":"Run","parameters":{"type":"object"}}})];
        let inspect = |_: &Value| None;
        let tag = format!("claude/expand-{}", crate::short_id());
        let mut history = vec![
            json!({"role":"system","content":"You are Writer."}),
            json!({"role":"user","content":"Please run it"}),
        ];
        let key_before = session_key_for(&tag, &history, &tools);
        let first = completion(&base, &tag, &history, &tools, &inspect, &spawn, &mut |_| {}).await.unwrap();
        let call = first["tool_calls"][0].clone();
        history.push(first);
        history.push(json!({"role":"tool","tool_call_id":call["id"],"content":"Exit: 0\nok"}));
        // Expand tool list mid-run (simulating enable_tools).
        tools.push(json!({"type":"function","function":{"name":"extra_summary","description":"Extra","parameters":{"type":"object"}}}));
        let key_after = session_key_for(&tag, &history, &tools);
        assert_ne!(key_before, key_after, "expanding tools must change session key");
        // Next turn triggers a fresh session whose MCP tools/list includes extra_summary.
        history.push(json!({"role":"user","content":"Please run it again"}));
        let second = completion(&base, &tag, &history, &tools, &inspect, &spawn, &mut |_| {}).await.unwrap();
        let call2 = second["tool_calls"][0].clone();
        history.push(second);
        history.push(json!({"role":"tool","tool_call_id":call2["id"],"content":"Exit: 0\nok2"}));
        let third = completion(&base, &tag, &history, &tools, &inspect, &spawn, &mut |_| {}).await.unwrap();
        let said = third["content"].as_str().unwrap();
        assert!(said.contains("tools=shell,extra_summary"), "expected expanded MCP tools, got: {said}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn usage_tracker_captures_tokens_across_stream_assistant_and_result_without_double_counting() {
        let mut t1 = TurnUsageTracker::default();
        let (mut inp, mut out) = (0u64, 0u64);
        let mut collect = |e: AgentEvent| {
            if let AgentEvent::Tokens { input, output } = e {
                inp += input;
                out += output;
            }
        };
        t1.record_event(&json!({
            "type": "stream_event",
            "event": {
                "type": "message_start",
                "message": { "id": "msg_1", "usage": { "input_tokens": 100, "cache_read_input_tokens": 900, "cache_creation_input_tokens": 50 } }
            }
        }), &mut collect);
        t1.record_event(&json!({
            "type": "stream_event",
            "event": { "type": "message_delta", "usage": { "output_tokens": 42 } }
        }), &mut collect);
        t1.record_event(&json!({
            "type": "assistant",
            "message": { "id": "msg_1", "usage": { "input_tokens": 100, "cache_read_input_tokens": 900, "cache_creation_input_tokens": 50, "output_tokens": 42 } }
        }), &mut collect);
        assert_eq!((inp, t1.cached, out), (1050, 900, 42));

        let mut t2 = TurnUsageTracker::default();
        let (mut inp2, mut out2) = (0u64, 0u64);
        let mut collect2 = |e: AgentEvent| {
            if let AgentEvent::Tokens { input, output } = e {
                inp2 += input;
                out2 += output;
            }
        };
        t2.record_event(&json!({
            "type": "stream_event",
            "event": { "type": "message_start", "message": { "id": "msg_2", "usage": {} } }
        }), &mut collect2);
        t2.record_event(&json!({
            "type": "assistant",
            "message": { "id": "msg_2", "usage": { "input_tokens": 200, "cache_read_input_tokens": 3000, "cache_creation_input_tokens": 100, "output_tokens": 80 } }
        }), &mut collect2);
        assert_eq!((inp2, t2.cached, out2), (3300, 3000, 80));

        let mut t3 = TurnUsageTracker::default();
        let (mut inp3, mut out3) = (0u64, 0u64);
        let mut collect3 = |e: AgentEvent| {
            if let AgentEvent::Tokens { input, output } = e {
                inp3 += input;
                out3 += output;
            }
        };
        t3.record_event(&json!({
            "type": "result",
            "modelUsage": {
                "claude-opus": { "inputTokens": 50, "cacheReadInputTokens": 4000, "cacheCreationInputTokens": 20, "outputTokens": 120 }
            }
        }), &mut collect3);
        assert_eq!((inp3, t3.cached, out3), (4070, 4000, 120));
    }

    #[test]
    fn one_message_served_over_several_rounds_is_counted_once() {
        let total = std::cell::Cell::new((0u64, 0u64));
        let mut count = |e: AgentEvent| {
            if let AgentEvent::Tokens { input, output } = e {
                total.set((total.get().0 + input, total.get().1 + output));
            }
        };
        let message = |id: &str| json!({"type":"assistant","message":{"id":id,"usage":{"input_tokens":10,"cache_read_input_tokens":990,"output_tokens":5}}});
        let result = json!({"type":"result","usage":{"input_tokens":20,"cache_read_input_tokens":1980,"output_tokens":10}});
        let mut t = TurnUsageTracker::default();
        for _ in 0..12 {
            t.begin_round();
            t.record_event(&message("m1"), &mut count);
        }
        t.begin_round();
        t.record_event(&message("m2"), &mut count);
        t.begin_round();
        t.record_event(&result, &mut count);
        assert_eq!(total.get(), (2000, 10), "twelve calls of one message, then a second message");
        // A turn without usage on its messages is still counted from its result.
        t.begin_round();
        t.record_event(&result, &mut count);
        assert_eq!(total.get(), (4000, 20));
        t.begin_round();
        t.record_event(&message("m1"), &mut count);
        assert_eq!(total.get(), (5000, 25), "an id used again in a later turn is a new message");
    }
}
