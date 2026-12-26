//! Codex, started as `codex exec --json`. It reads its instructions once, when a conversation
//! begins: what a bot learns later reaches it through the memory file, not through these.

use super::{Adapter, AgentEvent, Launch, ModelOption, RunInput, output, short, str_of};
use serde_json::Value;

/// Settings of a run that may look but not touch.
const LOOK_ONLY: [&str; 9] = [
    "--ignore-user-config", "--sandbox", "read-only", "--disable", "plugins",
    "-c", "approval_policy=\"never\"", "-c", "web_search=\"disabled\"",
];

pub struct Codex;

/// A `-c name=value` setting; the value is TOML, for which a JSON string will do.
fn setting(name: &str, value: &str) -> String {
    format!("{name}={}", Value::from(value))
}

impl Adapter for Codex {
    fn program(&self) -> &'static str {
        "codex"
    }

    fn launch(&mut self, run: &RunInput) -> Launch {
        let known = run.session_id.as_deref();
        let access = if run.read_only { &LOOK_ONLY[..] } else { &["--dangerously-bypass-approvals-and-sandbox"] };
        let model = run.model.clone().or_else(default_model);
        let effort = run.effort.as_deref().map(|effort| setting("model_reasoning_effort", effort));
        Launch::default()
            .words(["exec"])
            .words(known.map(|_| "resume"))
            .words(["--json", "--skip-git-repo-check"])
            .words(access.iter().copied())
            .option("-c", &setting("developer_instructions", &run.system))
            .option_if("-m", model.as_ref())
            .option_if("-c", effort.as_ref())
            .words(["--"])
            .words(known)
            .words([run.prompt.as_str()])
    }

    fn read(&mut self, line: &Value, tell: &mut dyn FnMut(AgentEvent)) {
        let item = &line["item"];
        match (str_of(line, "type"), str_of(item, "type")) {
            ("thread.started", _) => tell(AgentEvent::Session(str_of(line, "thread_id").into())),
            ("turn.failed" | "error", _) => {
                let reason = [&line["error"]["message"], &line["message"]].into_iter().find_map(Value::as_str);
                tell(AgentEvent::Error(reason.unwrap_or("Codex stopped with an error").into()));
            }
            ("item.completed", "agent_message") => {
                let text = str_of(item, "text");
                if !text.trim().is_empty() {
                    tell(AgentEvent::Text(text.into()));
                }
            }
            ("item.started", "" | "reasoning") => {}
            ("item.started", "command_execution") => {
                tell(AgentEvent::Tool { name: "shell".into(), detail: short(inner_command(str_of(item, "command"))) });
            }
            ("item.started", kind) => {
                let detail = match (str_of(item, "server"), str_of(item, "tool")) {
                    ("", _) | (_, "") => str_of(item, "query").to_owned(),
                    (server, tool) => [server, tool].join("."),
                };
                tell(AgentEvent::Tool { name: kind.into(), detail });
            }
            _ => {}
        }
    }

    /// `codex debug models` knows which models this login may use and how hard each can think.
    fn models(&self) -> Vec<ModelOption> {
        let list: Value = serde_json::from_str(&output("codex", &["debug", "models"])).unwrap_or_default();
        let entries = list["models"].as_array().map(Vec::as_slice).unwrap_or_default();
        let mut models = Vec::new();
        for entry in entries.iter().filter(|entry| entry["visibility"] == "list") {
            let id = str_of(entry, "slug").to_owned();
            let levels = entry["supported_reasoning_levels"].as_array().map(Vec::as_slice).unwrap_or_default();
            models.push(ModelOption {
                label: entry["display_name"].as_str().unwrap_or(&id).to_owned(),
                efforts: levels.iter().filter_map(|level| level["effort"].as_str()).map(str::to_owned).collect(),
                aliases: Vec::new(),
                id,
            });
        }
        models
    }
}

/// The command itself, without the shell Codex wraps around it: `bash -lc 'ls'` is `ls`.
fn inner_command(line: &str) -> &str {
    let quoted = [" -lc '", " -c '"].iter().find_map(|shell| line.split_once(shell));
    quoted.and_then(|(_, rest)| rest.strip_suffix('\'')).unwrap_or(line)
}

fn default_model() -> Option<String> {
    super::models("codex").into_iter().next().map(|model| model.id)
}

pub async fn quick_reply(model: Option<&str>, instructions: &str, prompt: &str) -> Option<String> {
    let mut command = tokio::process::Command::new("codex");
    command.args([
        "exec", "--json", "--ephemeral", "--skip-git-repo-check", "--ignore-user-config",
        "--sandbox", "read-only", "-c", "approval_policy=\"never\"", "--disable", "shell_tool",
        "--disable", "plugins", "-c", "web_search=\"live\"",
    ]);
    command.arg("-c").arg(format!("developer_instructions={}", Value::String(instructions.into())));
    if let Some(model) = model.map(str::to_owned).or_else(default_model) {
        command.args(["-m", &model]);
    }
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(45),
        command.args(["--", prompt]).stdin(std::process::Stdio::null()).kill_on_drop(true).output(),
    ).await.ok()?.ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout).lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| event["type"] == "item.completed" && event["item"]["type"] == "agent_message")
        .filter_map(|event| event["item"]["text"].as_str().map(str::to_owned))
        .last()
}

pub async fn usage() -> Option<Value> {
    use std::process::Stdio;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        let mut child = tokio::process::Command::new("codex")
            .arg("app-server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn().ok()?;
        let mut input = child.stdin.take()?;
        input.write_all(concat!(
            "{\"id\":1,\"method\":\"initialize\",\"params\":{\"clientInfo\":{\"name\":\"zev\",\"version\":\"0.1.0\"}}}\n",
            "{\"method\":\"initialized\"}\n",
            "{\"id\":2,\"method\":\"account/rateLimits/read\"}\n"
        ).as_bytes()).await.ok()?;
        let mut lines = BufReader::new(child.stdout.take()?).lines();
        while let Some(line) = lines.next_line().await.ok()? {
            let Ok(value) = serde_json::from_str::<Value>(&line) else { continue };
            if value["id"] != 2 { continue }
            let limits = value["result"]["rateLimits"].as_object()?;
            let windows = ["primary", "secondary"].iter()
                .filter_map(|name| limits.get(*name))
                .filter(|window| window["usedPercent"].is_number() && window["windowDurationMins"].is_number())
                .cloned().collect::<Vec<_>>();
            return (!windows.is_empty()).then(|| serde_json::json!(windows));
        }
        None
    }).await.ok().flatten()
}
