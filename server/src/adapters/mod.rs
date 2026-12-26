//! Harnesses: the programs that think for a bot (Claude Code, Codex, Pi). Everything one of them
//! needs lives in its own file; the server only knows the `Adapter` trait and the `AgentEvent`s
//! that come out of it. `process` runs the program itself.

pub mod antigravity;
mod claude;
pub mod claude_session;
pub mod cli_model;
mod codex;
mod pi;
mod process;
pub mod provider;

pub use process::{AbortReason, run};

use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// What a run reports while it works.
pub enum AgentEvent {
    /// A reply grows by this much.
    TextDelta(String),
    /// One whole reply, as it goes into the chat.
    Text(String),
    /// Forget the reply that was growing.
    ResetDraft,
    /// The reply being streamed has started a tool call: its text is narration, not a reply.
    /// Carries the tool's name when the provider already said it.
    ToolCallStarted(String),
    /// A tool is at work, with one line on what it does.
    Tool { name: String, detail: String },
    Progress(String),
    ActiveModel(String),
    /// Pass this id next time to go on with the same conversation.
    Session(String),
    Tokens { input: u64, output: u64 },
    Error(String),
}

/// One run, before a harness has turned it into a command line.
pub struct RunInput {
    /// Who the bot is, its rules and its memory; written anew for every run.
    pub system: String,
    pub prompt: String,
    pub model: Option<String>,
    /// How hard to think, in the harness's own word for it.
    pub effort: Option<String>,
    /// The conversation to go on with. Without one the harness starts a new one.
    pub session_id: Option<String>,
    pub read_only: bool,
    pub cwd: PathBuf,
    /// Where the harness may keep files of its own for this bot.
    pub state_dir: PathBuf,
    pub env: HashMap<String, String>,
}

/// A command line for a harness, put together piece by piece.
#[derive(Default)]
pub struct Launch {
    pub args: Vec<String>,
    /// The conversation's id, when it is already certain before the program starts.
    pub session: Option<String>,
}

impl Launch {
    fn words<'a>(mut self, words: impl IntoIterator<Item = &'a str>) -> Self {
        self.args.extend(words.into_iter().map(str::to_owned));
        self
    }
    fn option(self, name: &str, value: &str) -> Self {
        self.words([name, value])
    }
    fn option_if(self, name: &str, value: Option<&String>) -> Self {
        match value {
            Some(value) => self.option(name, value),
            None => self,
        }
    }
}

/// One harness. `launch` says how to start it, `read` turns each JSON line it prints into events.
pub trait Adapter: Send {
    fn program(&self) -> &'static str;
    fn launch(&mut self, run: &RunInput) -> Launch;
    fn read(&mut self, line: &Value, tell: &mut dyn FnMut(AgentEvent));
    /// The models this machine's login may use. Asks the program, so it can block for a second.
    fn models(&self) -> Vec<ModelOption>;
}

/// The harnesses by name. A new one needs its file, a line here and a line in `get`.
pub const NAMES: [&str; 3] = ["claude", "codex", "pi"];

pub fn get(name: &str) -> Option<Box<dyn Adapter>> {
    Some(match name {
        "claude" => Box::<claude::Claude>::default(),
        "codex" => Box::new(codex::Codex),
        "pi" => Box::new(pi::Pi),
        _ => return None,
    })
}

/// The harnesses this machine can start.
pub fn installed() -> Vec<&'static str> {
    let here = |name: &&str| get(name).is_some_and(|adapter| crate::screen::on_path(adapter.program()));
    NAMES.into_iter().filter(here).collect()
}

/// A model the owner can pick.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct ModelOption {
    pub id: String,
    pub label: String,
    /// The efforts it knows; none means it has no such setting.
    #[serde(default)]
    pub efforts: Vec<String>,
    /// Older or shorter names that mean this model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
}

/// The models of a harness. An answer is good for ten minutes; an empty one is asked again.
pub fn models(name: &str) -> Vec<ModelOption> {
    const GOOD_FOR: Duration = Duration::from_secs(10 * 60);
    static KNOWN: LazyLock<Mutex<HashMap<String, (Instant, Vec<ModelOption>)>>> = LazyLock::new(Mutex::default);
    let known = || KNOWN.lock().unwrap_or_else(|e| e.into_inner());

    let fresh = known().get(name).filter(|(asked, list)| !list.is_empty() && asked.elapsed() < GOOD_FOR).map(|(_, list)| list.clone());
    if let Some(list) = fresh {
        return list;
    }
    // Asked without the lock held: a slow program must not hold up the other harnesses.
    let list = get(name).map_or_else(Vec::new, |adapter| adapter.models());
    known().insert(name.to_owned(), (Instant::now(), list.clone()));
    list
}

/// What a command prints; nothing when it cannot run or fails.
pub fn output(program: &str, args: &[&str]) -> String {
    let done = std::process::Command::new(program).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output();
    match done {
        Ok(done) if done.status.success() => String::from_utf8_lossy(&done.stdout).into_owned(),
        _ => String::new(),
    }
}

#[derive(Debug, Clone)]
pub struct ModelError {
    pub message: String,
    pub limited: bool,
    pub resets_at: Option<u64>,
    /// The provider refused the request itself (HTTP 400, 413, 415 or 422).
    pub rejected: bool,
    /// Provider stop reason when the call produced one (`length`, `stop`, …).
    pub finish_reason: String,
    /// How many times this call was asked again before it failed.
    pub retries: usize,
}
impl Default for ModelError {
    fn default() -> Self {
        Self {
            message: String::new(),
            limited: false,
            resets_at: None,
            rejected: false,
            finish_reason: String::new(),
            retries: 0,
        }
    }
}
/// The provider ended the stream with an error of its own instead of a reply.
pub const STOPPED: &str = "Model provider stopped the response";
/// Prefix of the error for a reply with neither text nor a tool call; such replies are retried.
pub const EMPTY_REPLY: &str = "The model returned no reply or tool call";
impl ModelError {
    /// The stop reason, from the field or from `(finish_reason: …)` in the message.
    pub fn stop_reason(&self) -> &str {
        if !self.finish_reason.is_empty() {
            return &self.finish_reason;
        }
        self.message
            .split("finish_reason: ")
            .nth(1)
            .map(|s| s.trim_end_matches(')').trim())
            .unwrap_or("")
    }
    /// Empty because thinking or the answer hit the output cap, not because the model stalled.
    pub fn cut_off(&self) -> bool {
        matches!(self.stop_reason(), "length" | "max_tokens")
    }
    /// Worth asking the same model again: an empty reply or a dropped connection, not a refusal.
    /// A reply that hit the output cap is not retried at the same cap.
    pub fn transient(&self) -> bool {
        !self.limited
            && !self.rejected
            && !(self.message.starts_with(EMPTY_REPLY) && self.cut_off())
            && (self.message.starts_with(EMPTY_REPLY)
                || self.message.starts_with("Model API connection failed")
                || self.message.starts_with("Model stream interrupted")
                || self.message.starts_with("Model response interrupted")
                || self.message.starts_with("Model API returned HTTP 5"))
    }
}

/// Request settings for one model call.
#[derive(Debug, Clone, PartialEq)]
pub struct Sampling {
    /// Output token cap. Reasoning models spend part of it before any visible reply.
    pub max_tokens: u32,
    pub temperature: Option<f32>,
    /// Sent as `reasoning_effort` only when set: not every endpoint accepts it.
    pub reasoning_effort: Option<String>,
}
impl Default for Sampling {
    fn default() -> Self {
        Self {
            max_tokens: 65_536,
            temperature: None,
            reasoning_effort: None,
        }
    }
}

impl From<String> for ModelError {
    fn from(message: String) -> Self {
        let finish_reason = message
            .split("finish_reason: ")
            .nth(1)
            .map(|s| s.trim_end_matches(')').trim().to_string())
            .unwrap_or_default();
        Self {
            message,
            finish_reason,
            ..Self::default()
        }
    }
}
impl From<&str> for ModelError {
    fn from(s: &str) -> Self {
        s.to_string().into()
    }
}

/// What a tool call is about, on one line, whatever the harness calls its arguments.
pub fn describe(input: &Value) -> String {
    const TELLING: [&str; 8] = ["command", "cmd", "file_path", "path", "url", "query", "pattern", "description"];
    let found = TELLING.iter().map(|key| &input[*key]).find(|value| !value.is_null());
    let text = match found {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(words)) => words.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "),
        _ => return String::new(),
    };
    short(&text)
}

/// Text on one line, with single spaces, cut at 120 characters.
pub fn short(text: &str) -> String {
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    match line.char_indices().nth(120) {
        Some((end, _)) => line[..end].to_owned(),
        None => line,
    }
}

/// A text field, or "" when it is missing or something else.
pub fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

/// A random (version 4) UUID.
pub fn new_uuid() -> String {
    let random: [u8; 16] = crate::random_bytes(16).try_into().expect("16 random bytes");
    let marked = u128::from_be_bytes(random) & !(0xf << 76) & !(0b11 << 62) | 4 << 76 | 0b10 << 62;
    let hex = format!("{marked:032x}");
    [&hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]].join("-")
}

pub async fn quick_reply(bot: &crate::db::Bot, instructions: &str, prompt: &str) -> Option<String> {
    if crate::broker::enabled() {
        return provider::quick_reply(bot.model.as_deref()?, instructions, prompt).await;
    }
    match bot.harness.as_str() {
        "codex" => codex::quick_reply(bot.model.as_deref(), instructions, prompt).await,
        "pi" => provider::quick_reply(bot.model.as_deref()?, instructions, prompt).await,
        _ => None,
    }
}

pub async fn usage(name: &str) -> Option<serde_json::Value> {
    match name {
        "codex" => codex::usage().await,
        "claude" => claude::usage().await,
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn heard(name: &str, lines: &[Value]) -> Vec<String> {
        let mut adapter = get(name).unwrap();
        adapter.launch(&input(None));
        let mut heard = vec![];
        for line in lines {
            adapter.read(line, &mut |event| {
                heard.push(match event {
                    AgentEvent::TextDelta(t) => format!("+{t}"),
                    AgentEvent::Text(t) => format!("text {t}"),
                    AgentEvent::Tool { name, detail } => format!("{name}: {detail}"),
                    AgentEvent::Error(e) => format!("error {e}"),
                    AgentEvent::Session(_) => "session".into(),
                    AgentEvent::Tokens { input, output } => format!("{input}/{output}"),
                    _ => "other".into(),
                })
            });
        }
        heard
    }

    fn input(session: Option<&str>) -> RunInput {
        RunInput {
            system: "Be kind".into(),
            prompt: "@hello".into(),
            model: Some("m1".into()),
            effort: Some("high".into()),
            session_id: session.map(Into::into),
            read_only: false,
            cwd: "/".into(),
            state_dir: "/state".into(),
            env: HashMap::new(),
        }
    }

    fn line(name: &str, session: Option<&str>) -> String {
        get(name).unwrap().launch(&input(session)).args.join(" ")
    }

    #[test]
    fn command_lines_carry_the_model_the_rules_and_the_conversation() {
        let claude = line("claude", Some("c1"));
        assert!(claude.starts_with("-p --output-format stream-json --verbose") && claude.ends_with("--resume c1 --model m1 --effort high -- @hello"), "{claude}");
        assert!(line("claude", None).contains("--session-id "));
        let codex = line("codex", Some("c1"));
        assert!(codex.starts_with("exec resume --json --skip-git-repo-check --dangerously-bypass-approvals-and-sandbox"), "{codex}");
        assert!(codex.contains("developer_instructions=\"Be kind\" -m m1 -c model_reasoning_effort=\"high\"") && codex.ends_with("-- c1 @hello"), "{codex}");
        let pi = line("pi", Some("c1"));
        assert!(pi.contains("--session-dir /state/pi-sessions --session-id c1") && pi.ends_with("--thinking high --  @hello"), "{pi}");
    }

    #[test]
    fn harness_lines_become_events() {
        assert_eq!(
            heard("claude", &[
                json!({"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"He"}}}),
                json!({"type":"assistant","message":{"content":[{"type":"text","text":"Hello"},{"type":"text","text":" "},{"type":"tool_use","name":"Bash","input":{"command":"ls  -l"}}]}}),
                json!({"type":"result","is_error":true,"result":"Out of credit"}),
                json!({"type":"result","is_error":false,"result":"Fine"}),
            ]),
            ["+He", "session", "text Hello", "Bash: ls -l", "error Out of credit"]
        );
        assert_eq!(
            heard("codex", &[
                json!({"type":"thread.started","thread_id":"t"}),
                json!({"type":"item.started","item":{"type":"command_execution","command":"/bin/bash -lc 'echo hi'"}}),
                json!({"type":"item.started","item":{"type":"mcp_tool_call","server":"a","tool":"b"}}),
                json!({"type":"item.started","item":{"type":"reasoning"}}),
                json!({"type":"item.completed","item":{"type":"agent_message","text":"Hi"}}),
                json!({"type":"turn.failed","error":{"message":"No"}}),
            ]),
            ["session", "shell: echo hi", "mcp_tool_call: a.b", "text Hi", "error No"]
        );
        assert_eq!(
            heard("pi", &[
                json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"H"}}),
                json!({"type":"tool_execution_start","toolName":"read","args":{"path":"a.md"}}),
                json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"Hi"}],"stopReason":"error","errorMessage":"Bad"}}),
                json!({"type":"message_end","message":{"role":"user","content":[{"type":"text","text":"Me"}]}}),
            ]),
            ["+H", "read: a.md", "text Hi", "error Bad"]
        );
    }

    #[test]
    fn small_helpers() {
        let id = new_uuid();
        assert!(id.len() == 36 && &id[14..15] == "4" && "89ab".contains(&id[19..20]), "{id}");
        assert_ne!(id, new_uuid());
        assert_eq!(describe(&json!({"cmd": ["git", "status"]})), "git status");
        assert_eq!(describe(&json!({"other": 1})), "");
        assert_eq!(short(&"ö ".repeat(100)).chars().count(), 120);
    }

    #[tokio::test]
    async fn a_run_reports_its_exit_and_stops_with_everything_it_started() {
        struct Shell(&'static str);
        impl Adapter for Shell {
            fn program(&self) -> &'static str { "sh" }
            fn launch(&mut self, _: &RunInput) -> Launch { Launch::default().words(["-c", self.0]) }
            fn read(&mut self, line: &Value, tell: &mut dyn FnMut(AgentEvent)) { tell(AgentEvent::Text(str_of(line, "t").into())) }
            fn models(&self) -> Vec<ModelOption> { vec![] }
        }
        async fn go(script: &'static str, stop: bool) -> Vec<String> {
            let (tx, rx) = tokio::sync::watch::channel(None);
            if stop {
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    let _ = tx.send(Some("stopped"));
                    std::future::pending::<()>().await;
                });
            }
            let mut heard = vec![];
            run(Box::new(Shell(script)), input(None), rx, |event| match event {
                AgentEvent::Text(t) => heard.push(t),
                AgentEvent::Error(e) => heard.push(format!("error {e}")),
                _ => {}
            }).await;
            heard
        }
        assert_eq!(go("echo noise; echo '{\"t\":\"a\"}'; printf '{\"t\":\"b\"}'", false).await, ["a", "b"]);
        assert_eq!(go("for i in 1 2 3 4; do echo line $i >&2; done; exit 3", false).await, ["error line 2\nline 3\nline 4"]);
        assert!(go("exit 3", false).await[0].contains("sh exited with"));
        let began = Instant::now();
        assert!(go("sleep 30 & sleep 30", true).await.is_empty(), "a stop is no error");
        assert!(began.elapsed() < Duration::from_secs(4), "the child of the child ended too");
    }
}
