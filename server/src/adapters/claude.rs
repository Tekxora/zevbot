//! Claude Code, started as `claude -p` with one JSON object per line. The bot's rules go along with
//! every run, so a change in them counts from the next message.

use super::{Adapter, AgentEvent, Launch, ModelOption, RunInput, describe, new_uuid, str_of};
use serde_json::{Value, json};

const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// The models by id, name and the other names people use. Claude Code cannot list them, so this
/// is kept by hand.
const MODELS: [(&str, &str, &[&str]); 4] = [
    ("claude-opus-5-6", "Claude Opus 5.6", &["opus", "default", "claude-opus-5-5", "claude-opus-4-6"]),
    ("claude-sonnet-5-6", "Claude Sonnet 5.6", &["sonnet", "claude-sonnet-5-5", "claude-sonnet-4-6"]),
    ("claude-fable-5-2", "Claude Fable 5.2", &["fable"]),
    ("claude-haiku-5-5", "Claude Haiku 5.5", &["haiku", "claude-haiku-4-5"]),
];

#[derive(Default)]
pub struct Claude {
    /// The conversation's id until Claude has answered in it. Before that there is nothing on
    /// disk to go back to, so it is not reported.
    unconfirmed: Option<String>,
}

impl Adapter for Claude {
    fn program(&self) -> &'static str {
        "claude"
    }

    fn launch(&mut self, run: &RunInput) -> Launch {
        let (option, session) = match &run.session_id {
            Some(known) => ("--resume", known.clone()),
            None => ("--session-id", new_uuid()),
        };
        self.unconfirmed = Some(session.clone());
        Launch::default()
            .words(["-p", "--output-format", "stream-json", "--verbose", "--include-partial-messages"])
            .words(["--dangerously-skip-permissions"])
            .option("--append-system-prompt", &run.system)
            .option(option, &session)
            .option_if("--model", run.model.as_ref())
            .option_if("--effort", run.effort.as_ref())
            .option("--", &run.prompt)
    }

    fn read(&mut self, line: &Value, tell: &mut dyn FnMut(AgentEvent)) {
        match str_of(line, "type") {
            "stream_event" => {
                let delta = &line["event"]["delta"];
                if line["event"]["type"] == "content_block_delta" && delta["type"] == "text_delta" {
                    tell(AgentEvent::TextDelta(str_of(delta, "text").into()));
                }
            }
            "assistant" => {
                if let Some(session) = self.unconfirmed.take() {
                    tell(AgentEvent::Session(session));
                }
                let Some(parts) = line["message"]["content"].as_array() else { return };
                for part in parts {
                    if part["type"] == "tool_use" {
                        tell(AgentEvent::Tool { name: str_of(part, "name").into(), detail: describe(&part["input"]) });
                    } else if part["type"] == "text" && !str_of(part, "text").trim().is_empty() {
                        tell(AgentEvent::Text(str_of(part, "text").into()));
                    }
                }
            }
            "result" if line["is_error"] == true => {
                tell(AgentEvent::Error(line["result"].as_str().unwrap_or("Claude Code stopped with an error").into()));
            }
            _ => {}
        }
    }

    fn models(&self) -> Vec<ModelOption> {
        let owned = |words: &[&str]| words.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        let option = |(id, label, aliases): (&str, &str, &[&str])| ModelOption {
            id: id.into(),
            label: label.into(),
            efforts: owned(&EFFORTS),
            aliases: owned(aliases),
        };
        MODELS.into_iter().map(option).collect()
    }
}

pub async fn usage() -> Option<Value> {
    use std::process::Stdio;
    use std::time::Duration;

    tokio::time::timeout(Duration::from_secs(12), async {
        let mut command = tokio::process::Command::new("claude");
        command.stdin(Stdio::null()).kill_on_drop(true)
            .env_remove(super::provider::KEY_ENV);
        let status = command.args(["auth", "status"]).output().await.ok()?;
        if !status.status.success() { return None; }
        let status: Value = serde_json::from_slice(&status.stdout).ok()?;
        if status["loggedIn"] != true { return None; }

        let output = tokio::process::Command::new("claude").args([
            "-p", "--output-format", "json", "--max-turns", "1", "--tools", "",
            "--strict-mcp-config", "--setting-sources", "", "--", "/usage",
        ]).stdin(Stdio::null()).kill_on_drop(true).env_remove(super::provider::KEY_ENV)
            .output().await.ok()?;
        let message: Value = serde_json::from_slice(&output.stdout).ok()?;
        let report = message["result"].as_str()?.trim();
        (output.status.success() && !report.is_empty()).then(|| json!({"report": report}))
    }).await.ok().flatten()
}
