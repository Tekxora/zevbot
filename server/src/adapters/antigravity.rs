//! Google Antigravity through its own command line program, `agy` (ADR 0059).
//!
//! The unmodified program runs as the agent, in the headless mode Google documents. ZevBot's tools
//! reach it the supported way, as an MCP server, and the bot's instructions as a custom agent.
//! ZevBot never reads the sign-in: it stays in the folder `agy` keeps it in.
//!
//! `claude_session` runs the conversation. This file says how to start `agy`, and turns the lines
//! it prints into the ones that module already reads.
use super::{ModelOption, claude_session::SERVER};
use serde_json::{Value, json};
use std::{collections::HashSet, path::Path};

/// The part of a model id before the slash.
pub const ID: &str = "antigravity";
const AGENT: &str = "zevbot";

/// Files of one session: the agent, ZevBot's tools, and which of agy's own tools stay off.
pub fn write_session(dir: &Path, relay: (&str, &str), tools: &[Value]) -> Result<(), String> {
    let failed = |_| "Cannot prepare the Antigravity session".to_string();
    let system = std::fs::read_to_string(dir.join("system.md")).map_err(failed)?;
    std::fs::create_dir_all(dir.join("agents")).map_err(failed)?;
    let agent = format!("---\nname: {AGENT}\ndescription: A ZevBot teammate.\nmainAgent: true\nsubagent: false\n---\n{system}");
    std::fs::write(dir.join("agents").join(format!("{AGENT}.md")), agent).map_err(failed)?;
    // Eager: the model sees each tool at once and need not read its description from a file.
    let eager: serde_json::Map<String, Value> =
        tools.iter().filter_map(|t| t["function"]["name"].as_str()).map(|n| (n.to_string(), json!({"eager":true}))).collect();
    let servers = if tools.is_empty() {
        json!({})
    } else {
        // -1: a tool may wait for the owner's answer for as long as that takes.
        json!({SERVER:{"command":relay.0,"args":[relay.1],"tools":eager,"timeoutSeconds":-1}})
    };
    std::fs::write(dir.join("mcp_config.json"), json!({"mcpServers":servers}).to_string()).map_err(failed)?;
    // The broker checks and carries out every action, so agy's own tools are refused.
    let settings = json!({"agentMode":"","permissions":{
        "allow":[format!("mcp({SERVER}/*)")],
        "deny":["command(*)","read_file(*)","write_file(*)","read_url(*)","execute_url(*)","download_url(*)"]
    }});
    std::fs::write(dir.join("settings.json"), settings.to_string()).map_err(failed)
}

pub fn args(model: &str, settings: &str) -> Vec<String> {
    ["--input-format", "stream-json", "--output-format", "stream-json", "--disable-slash-commands", "--settings", settings, "--agent", AGENT, "--model", model]
        .map(String::from)
        .into()
}

/// A tool of ours as agy names it.
pub fn tool_name(name: &str) -> String {
    format!("mcp_{SERVER}_{name}")
}

/// `agy models` prints one model a line: its id, a tab (into a pipe) or spaces (on a terminal), its name.
pub fn parse_models(text: &str) -> Vec<ModelOption> {
    let id_like = |s: &str| s.len() <= 100 && s.starts_with(|c: char| c.is_ascii_alphanumeric()) && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | ':'));
    let mut seen = HashSet::new();
    text.lines()
        .filter_map(|line| line.trim().split_once('\t').or_else(|| line.trim().split_once("  ")))
        .map(|(id, label)| (id.trim(), label.trim()))
        .filter(|(id, label)| id_like(id) && !label.is_empty() && label.len() <= 120 && seen.insert(id.to_string()))
        .map(|(id, label)| ModelOption { id: id.into(), label: label.into(), efforts: vec![], aliases: vec![] })
        .collect()
}

/// The code Google shows after sign-in; the whole address of that page works too.
pub fn sign_in_code(raw: &str) -> Option<String> {
    let raw = raw.trim().trim_matches(['"', '\'', '`']);
    if raw.is_empty() || raw.len() > 8192 || raw.contains(char::is_whitespace) || raw.contains(char::is_control) {
        return None;
    }
    if raw.starts_with("https://") {
        let url = reqwest::Url::parse(raw).ok()?;
        return url.query_pairs().find(|(k, v)| k == "code" && !v.is_empty()).map(|(_, v)| v.into_owned());
    }
    Some(raw.into())
}

/// Turns agy's stream into the lines `claude_session` reads.
#[derive(Default)]
pub struct Stream {
    /// The reply that is growing, and which step it belongs to.
    text: String,
    step: Option<u64>,
    /// Tool steps already reported as begun and as finished.
    begun: HashSet<u64>,
    finished: HashSet<u64>,
}

impl Stream {
    pub fn read(&mut self, line: &str) -> Vec<Value> {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return vec![] };
        match v["event"].as_str().unwrap_or("") {
            "step_update" => self.step(&v["step_update"]),
            "result" => {
                let mut out = self.flush(&Value::Null);
                let r = &v["result"];
                let failed = r["status"] != "SUCCESS";
                let said = if failed { &r["error"] } else { &r["response"] };
                let said = said.as_str().unwrap_or("");
                let mut end = json!({"type":"result","is_error":failed,"result":said});
                if failed && over_limit(said) {
                    end["error"] = json!({"code":"usage_limit_exceeded"});
                }
                out.push(end);
                out
            }
            _ => vec![],
        }
    }

    fn step(&mut self, s: &Value) -> Vec<Value> {
        let index = s["step_index"].as_u64().unwrap_or(0);
        let done = s["state"] == "DONE";
        match s["step_type"].as_str().unwrap_or("") {
            "agent_response" => {
                let mut out = if self.step.is_some_and(|open| open != index) { self.flush(&Value::Null) } else { vec![] };
                self.step = Some(index);
                if let Some(delta) = s["text_delta"].as_str().filter(|d| !d.is_empty()) {
                    self.text.push_str(delta);
                    out.push(json!({"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":delta}}}));
                }
                if done {
                    out.extend(self.flush(&s["usage"]));
                }
                out
            }
            "tool" => {
                let Some(name) = our_tool(s) else { return vec![] };
                let mut out = self.flush(&Value::Null);
                if self.begun.insert(index) {
                    out.push(json!({"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"tool_use","name":format!("mcp__{SERVER}__{name}")}}}));
                }
                if done && self.finished.insert(index) {
                    out.push(json!({"type":"user","message":{"content":[{"type":"tool_result"}]}}));
                }
                out
            }
            _ => vec![],
        }
    }

    /// The reply so far as one whole message.
    fn flush(&mut self, usage: &Value) -> Vec<Value> {
        let text = std::mem::take(&mut self.text);
        let Some(step) = self.step.take() else { return vec![] };
        let count = |key: &str| usage[key].as_u64().unwrap_or(0);
        if text.trim().is_empty() && usage.is_null() {
            return vec![];
        }
        vec![json!({"type":"assistant","message":{
            "id":format!("step-{step}"),
            "content":[{"type":"text","text":text.trim()}],
            "usage":{"input_tokens":count("input_tokens"),"cache_read_input_tokens":count("cache_read_tokens"),"output_tokens":count("output_tokens")}
        }})]
    }
}

/// The name of a tool of ours in a tool step; None for one of agy's own.
fn our_tool(s: &Value) -> Option<String> {
    let name = s["tool_name"].as_str().or(s["tool_info"]["name"].as_str())?;
    if let Some(ours) = name.strip_prefix(&tool_name("")) {
        return Some(ours.into());
    }
    let call = &s["tool_info"]["parameters"];
    (name == "call_mcp_tool" && call["ServerName"] == SERVER).then(|| call["ToolName"].as_str().unwrap_or("").to_string())
}

fn over_limit(error: &str) -> bool {
    let e = error.to_ascii_lowercase();
    ["resource_exhausted", "resource exhausted", "quota", "usage limit", "rate limit", "too many requests"].iter().any(|w| e.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_model_of_the_account_is_listed() {
        let list = parse_models("Available models:\ngemini-4-neon-high            Gemini Neon (High)\ngemini-4-neon-low             Gemini Neon (Low)\nclaude-sonnet-5-6-thinking  Claude Sonnet 5.6\ngemini-4-neon-low             Gemini Neon (Low)\n...\n\nnot a model line\n");
        let ids: Vec<&str> = list.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["gemini-4-neon-high", "gemini-4-neon-low", "claude-sonnet-5-6-thinking"]);
        assert_eq!(super::super::cli_model::clean_model_label(&list[0].label, &list[0].id), "Gemini Neon (High)");
        // Into a pipe, which is how ZevBot runs it, a tab stands between them.
        let piped = parse_models("gemini-4-neon-high\tGemini Neon (High)\nclaude-sonnet-5-6-thinking\tClaude Sonnet 5.6\n");
        assert_eq!(piped.iter().map(|m| (m.id.as_str(), m.label.as_str())).collect::<Vec<_>>(), [("gemini-4-neon-high", "Gemini Neon (High)"), ("claude-sonnet-5-6-thinking", "Claude Sonnet 5.6")]);
    }

    #[test]
    fn sign_in_codes_are_cleaned() {
        assert_eq!(sign_in_code(" 4/0Abc-_x \n").unwrap(), "4/0Abc-_x");
        assert_eq!(sign_in_code("https://antigravity.google/oauth-callback?state=s&code=4%2F0Abc").unwrap(), "4/0Abc");
        assert!(sign_in_code("two words").is_none());
        assert!(sign_in_code("https://example.com/?state=s").is_none());
    }

    #[test]
    fn the_stream_becomes_what_the_session_reads() {
        let mut s = Stream::default();
        let mut feed = |v: Value| s.read(&v.to_string());
        assert!(feed(json!({"event":"init","init":{}})).is_empty());
        let text = feed(json!({"event":"step_update","step_update":{"step_index":2,"state":"ACTIVE","step_type":"agent_response","text_delta":"Look"}}));
        assert_eq!(text[0]["event"]["delta"]["text"], "Look");
        let whole = feed(json!({"event":"step_update","step_update":{"step_index":2,"state":"DONE","step_type":"agent_response","text_delta":"ing.\n","usage":{"input_tokens":5,"output_tokens":3,"cache_read_tokens":7}}}));
        assert_eq!(whole[1]["message"]["content"][0]["text"], "Looking.");
        assert_eq!(whole[1]["message"]["usage"]["cache_read_input_tokens"], 7);
        let begun = feed(json!({"event":"step_update","step_update":{"step_index":3,"state":"ACTIVE","step_type":"tool","tool_name":"mcp_zev_shell"}}));
        assert_eq!(begun[0]["event"]["content_block"]["name"], "mcp__zev__shell");
        let ended = json!({"event":"step_update","step_update":{"step_index":3,"state":"DONE","step_type":"tool","tool_name":"mcp_zev_shell"}});
        assert_eq!(feed(ended.clone())[0]["type"], "user");
        assert!(feed(ended).is_empty(), "a result counts once");
        let own = feed(json!({"event":"step_update","step_update":{"step_index":4,"state":"DONE","step_type":"tool","tool_name":"run_command"}}));
        assert!(own.is_empty());
        let end = feed(json!({"event":"result","result":{"status":"ERROR","error":"RESOURCE_EXHAUSTED: quota"}}));
        assert_eq!((&end[0]["is_error"], &end[0]["error"]["code"]), (&json!(true), &json!("usage_limit_exceeded")));
    }

    #[test]
    fn its_own_tools_stay_off() {
        let dir = std::env::temp_dir().join(format!("zev-agy-files-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("system.md"), "You are Writer.").unwrap();
        write_session(&dir, ("/zev-mcp", "/zev-session/mcp.sock"), &[json!({"function":{"name":"shell"}})]).unwrap();
        let read = |n: &str| -> Value { serde_json::from_slice(&std::fs::read(dir.join(n)).unwrap()).unwrap() };
        let deny = read("settings.json")["permissions"]["deny"].to_string();
        assert!(["command(*)", "read_file(*)", "write_file(*)"].iter().all(|r| deny.contains(r)));
        assert_eq!(read("mcp_config.json")["mcpServers"]["zev"]["tools"]["shell"]["eager"], true);
        assert!(std::fs::read_to_string(dir.join("agents/zevbot.md")).unwrap().ends_with("---\nYou are Writer."));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
