//! Pi, started as `pi --mode json`. Its conversations are files in the bot's own folder, and the
//! id is ours to choose: the same id opens the same conversation again.

use super::{Adapter, AgentEvent, Launch, ModelOption, RunInput, describe, new_uuid, output, provider, str_of};
use serde_json::Value;

const EFFORTS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

pub struct Pi;

impl Adapter for Pi {
    fn program(&self) -> &'static str {
        "pi"
    }

    fn launch(&mut self, run: &RunInput) -> Launch {
        let session = run.session_id.clone().unwrap_or_else(|| "s-".to_owned() + &new_uuid());
        let folder = run.state_dir.join("pi-sessions");
        // Pi opens a file when a prompt begins with "@"; a space in front keeps it a message.
        let guard = if run.prompt.starts_with('@') { " " } else { "" };
        let mut launch = Launch::default()
            .option("--mode", "json")
            .option("--session-dir", &folder.to_string_lossy())
            .option("--session-id", &session)
            .option("--append-system-prompt", &run.system)
            .option_if("--model", run.model.as_ref())
            .option_if("--thinking", run.effort.as_ref())
            .option("--", &format!("{guard}{}", run.prompt));
        launch.session = Some(session);
        launch
    }

    fn read(&mut self, line: &Value, tell: &mut dyn FnMut(AgentEvent)) {
        let message = &line["message"];
        match str_of(line, "type") {
            "message_update" => {
                let update = &line["assistantMessageEvent"];
                if update["type"] == "text_delta" {
                    tell(AgentEvent::TextDelta(str_of(update, "delta").into()));
                }
            }
            "tool_execution_start" => tell(AgentEvent::Tool { name: str_of(line, "toolName").into(), detail: describe(&line["args"]) }),
            "message_end" if message["role"] == "assistant" => finished(message, tell),
            _ => {}
        }
    }

    /// `pi --list-models` prints a table: provider, model, context, longest answer, thinking, images.
    fn models(&self) -> Vec<ModelOption> {
        let table = output("pi", &["--list-models"]);
        let mut models = Vec::new();
        for row in table.lines().skip(1) {
            let cells: Vec<&str> = row.split_whitespace().collect();
            let [provider, model, ..] = cells[..] else { continue };
            let efforts = if cells.get(4) == Some(&"yes") { &EFFORTS[..] } else { &[] };
            let id = [provider, model].join("/");
            models.push(ModelOption { label: id.clone(), id, efforts: efforts.iter().map(|e| e.to_string()).collect(), aliases: Vec::new() });
        }
        models
    }
}

fn finished(message: &Value, tell: &mut dyn FnMut(AgentEvent)) {
    // Only the owner's own provider is billed to the owner's key, so only that is counted.
    if message["provider"] == provider::PROVIDER_ID
        && let (Some(input), Some(output)) = (message["usage"]["input"].as_u64(), message["usage"]["output"].as_u64())
    {
        tell(AgentEvent::Tokens { input, output });
    }
    let parts = message["content"].as_array().map(Vec::as_slice).unwrap_or_default();
    for text in parts.iter().filter(|part| part["type"] == "text").map(|part| str_of(part, "text")) {
        if !text.trim().is_empty() {
            tell(AgentEvent::Text(text.into()));
        }
    }
    if message["stopReason"] == "error" {
        let reason = message["errorMessage"].as_str().unwrap_or("Pi stopped with an error");
        tell(AgentEvent::Error(reason.into()));
    }
}
