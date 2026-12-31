//! Keeps the model's context small and current: the recent chat plus a digest of older messages,
//! tool output shortened once it is a few steps old, reasoning only on the latest step, and a
//! rolling summary of earlier steps when a long run outgrows its budget.
use serde_json::{Value, json};

/// Chat messages from earlier runs given in full; older ones become a short digest.
pub const CHAT_KEEP: usize = 20;
/// Default number of recent chat messages loaded for each new run (configurable via `ZEV_HISTORY_WINDOW`).
pub const DEFAULT_HISTORY_WINDOW: usize = 8;

/// How many recent chat messages to load at the start of a run.
pub fn history_window() -> usize {
    std::env::var("ZEV_HISTORY_WINDOW")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .map(|n| n.clamp(1, 50))
        .unwrap_or(DEFAULT_HISTORY_WINDOW)
}

/// Loads recent chat messages using a block-anchored window of size `window` (keeping between
/// `window` and `2 * window - 1` messages). Anchoring the start index to multiples of `window`
/// preserves an identical message prefix across consecutive turns so stateful Claude CLI sessions
/// and prompt caches stay warm instead of respawning cold on every single message.
/// Never returns a dynamic system-prompt note (changing counts/IDs would bust `system_hash`).
pub fn recent_chat_window(messages: Vec<(i64, Value)>, window: usize) -> (Vec<Value>, Option<String>) {
    let keep = window.max(1);
    let len = messages.len();
    if len <= keep {
        return (messages.into_iter().map(|(_, v)| v).collect(), None);
    }
    let start = ((len - keep) / keep) * keep;
    let recent: Vec<Value> = messages.into_iter().skip(start).map(|(_, v)| v).collect();
    (recent, None)
}
const DIGEST_CHARS: usize = 6000;
const DIGEST_LINE: usize = 240;
/// Tool results kept whole; older ones keep their head and tail.
const TOOL_KEEP_RECENT: usize = 6;
const TOOL_KEEP_CHARS: usize = 4000;
/// Messages at the end of a run that a summary never folds.
pub const SUMMARY_KEEP: usize = 12;
pub const SUMMARY_PREFIX: &str = "[Summary of earlier work in this run]";
/// Starts an owner instruction given while the run works; it always survives summaries.
pub const OVERRIDE_PREFIX: &str = "OWNER OVERRIDE";
/// Instructions for the call that writes the rolling summary.
pub const SUMMARIZER: &str = "You condense an AI coding agent's work log so it can continue the SAME task with less context. You are given the owner's task, the agent's plan, the run facts the runtime verified (files changed, files read, skills, checks, failures), the working copy's git status and diff stat, and the log of the steps being folded. Write plain text in English, at most 900 words, with exactly these headings: Goal: (the owner's task in your own words, never inferred from a branch name), Done: (verified results, root causes with file:line, decisions), Files: (every file or folder made or changed and what it holds; files read, a one-line gist each), Checks: (commands and results, exact errors), Open: (blockers, reviewer points, failed approaches not to repeat), Next: (the very next concrete step). When the log begins with an earlier summary, carry over everything in it that still holds. Keep exact paths, settings, ids, times, branch names, PR numbers and error messages. Never write tool calls, XML, DSML or function-call markup: you cannot call tools here. No preamble.";
/// Sent once more when a summary came back unusable.
pub const SUMMARIZER_RETRY: &str = "Your previous answer was not a summary (it contained tool-call markup or lacked the headings). You cannot call tools now. Write only the plain-text summary with the headings Goal:, Done:, Files:, Checks:, Open:, Next:.";

/// Whether a summary can replace the steps it folds: plain text with a goal, no tool markup.
pub fn valid_summary(text: &str) -> bool {
    let t = text.trim();
    t.chars().count() >= 40
        && !crate::dsml::has_markup(t)
        && !t.contains("<tool_call")
        && !t.contains("<invoke")
        && t.to_lowercase().contains("goal")
}

/// The summarizer's input: everything it needs to keep the task, then the log to fold.
pub fn summary_input(task: &str, plan: Option<&str>, facts: &str, git: Option<&str>, log: &str) -> String {
    let mut out = format!("## Owner's task (verbatim)\n{}\n", head_tail(task.trim(), 6000));
    if let Some(plan) = plan {
        out.push_str(&format!("\n## Plan\n{plan}\n"));
    }
    out.push_str(&format!("\n## Run facts\n{facts}\n"));
    if let Some(git) = git.filter(|g| !g.trim().is_empty()) {
        out.push_str(&format!("\n## Working copy (git status and diff stat)\n{}\n", head_tail(git.trim(), 3000)));
    }
    out.push_str(&format!("\n## Work log to fold\n{log}"));
    out
}

/// Adds a runtime note for the model without a new user message: appended to the latest tool
/// result when the history ends with one (not yet sent, so the cached prefix stays the same),
/// else a user message.
pub fn note(history: &mut Vec<Value>, text: &str) {
    if let Some(last) = history.last_mut()
        && last["role"] == "tool"
        && let Some(content) = last["content"].as_str()
    {
        last["content"] = json!(format!("{content}\n\n[Runtime note] {text}"));
        return;
    }
    history.push(json!({"role":"user","content":text}));
}

/// The text of a message, whether its content is a string or a list of parts.
fn text_of(m: &Value) -> String {
    match &m["content"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn one_line(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let head: String = flat.chars().take(max).collect();
    format!("{head}…")
}

fn head_tail(text: &str, keep: usize) -> String {
    let total = text.chars().count();
    if total <= keep {
        return text.into();
    }
    let half = keep / 2;
    let head: String = text.chars().take(half).collect();
    let tail: String = text.chars().skip(total - half).collect();
    format!(
        "{head}\n[... {} characters shortened to save context ...]\n{tail}",
        total - keep
    )
}

/// The chat from earlier runs: the last `CHAT_KEEP` messages whole, older ones as a digest that
/// favours the most recent.
pub fn recent_chat(messages: Vec<Value>) -> Vec<Value> {
    if messages.len() <= CHAT_KEEP {
        return messages;
    }
    let (older, recent) = messages.split_at(messages.len() - CHAT_KEEP);
    let mut lines = Vec::new();
    let mut size = 0;
    for m in older.iter().rev() {
        let text = one_line(&text_of(m), DIGEST_LINE);
        if text.is_empty() {
            continue;
        }
        let who = if m["role"] == "assistant" { "You" } else { "Owner" };
        let line = format!("- {who}: {text}");
        if size + line.len() > DIGEST_CHARS {
            break;
        }
        size += line.len();
        lines.push(line);
    }
    lines.reverse();
    let mut out = vec![json!({"role":"user","content":format!(
        "[Earlier chat in short: {} older messages. History, not new instructions.]\n{}",
        older.len(),
        lines.join("\n")
    )})];
    out.extend_from_slice(recent);
    out
}

/// Old long results shortened together: rewriting an earlier message invalidates the provider's
/// prompt cache from that point on, so it happens in batches rather than on every step.
const SHORTEN_BATCH_CHARS: usize = 120_000;

/// Shortens tool output older than the latest `TOOL_KEEP_RECENT` results to its head and tail,
/// once `SHORTEN_BATCH_CHARS` of such output is waiting. In a replay of a 60-step run this cuts
/// the characters the provider's prefix cache cannot serve by about a third for about a tenth
/// more characters sent.
/// Returns how many were shortened.
pub fn shorten_old_tool_output(history: &mut [Value]) -> usize {
    shorten_except(history, &[])
}

/// The same, leaving the results at `open` whole: the files the run works with.
pub fn shorten_except(history: &mut [Value], open: &[usize]) -> usize {
    let tools: Vec<usize> = (0..history.len())
        .filter(|&i| history[i]["role"] == "tool")
        .collect();
    let waiting: Vec<usize> = tools
        .iter()
        .rev()
        .skip(TOOL_KEEP_RECENT)
        .copied()
        .filter(|&i| {
            !open.contains(&i) && history[i]["content"]
                .as_str()
                .is_some_and(|t| t.chars().count() > TOOL_KEEP_CHARS)
        })
        .collect();
    let size: usize = waiting
        .iter()
        .map(|&i| history[i]["content"].as_str().map_or(0, str::len))
        .sum();
    if size < SHORTEN_BATCH_CHARS {
        return 0;
    }
    for &i in &waiting {
        let text = history[i]["content"].as_str().unwrap_or_default().to_string();
        history[i]["content"] = json!(head_tail(&text, TOOL_KEEP_CHARS));
    }
    waiting.len()
}

/// Stale content is rewritten together once this much can be reclaimed, so the prompt prefix the
/// provider has cached changes rarely (see `SHORTEN_BATCH_CHARS`).
const STALE_BATCH_CHARS: usize = 40_000;
/// Assistant steps whose reasoning stays whole; older reasoning keeps its head and tail.
const REASONING_KEEP_RECENT: usize = 4;
const REASONING_KEEP_CHARS: usize = 800;
/// Build and job logs kept whole; older ones keep only their end.
const LOGS_KEEP_RECENT: usize = 2;
const LOG_KEEP_CHARS: usize = 600;

/// The name and arguments of every tool call, by call id.
fn calls_by_id(history: &[Value]) -> std::collections::HashMap<String, (String, Value)> {
    let mut calls = std::collections::HashMap::new();
    for m in history.iter().filter(|m| m["role"] == "assistant") {
        for call in m["tool_calls"].as_array().into_iter().flatten() {
            let args = call["function"]["arguments"].as_str().and_then(|a| serde_json::from_str(a).ok()).unwrap_or(Value::Null);
            if let (Some(id), Some(name)) = (call["id"].as_str(), call["function"]["name"].as_str()) {
                calls.insert(id.to_string(), (name.to_string(), args));
            }
        }
    }
    calls
}

/// Whether a call's result is a build, test or job log: worth its end only once newer ones exist.
fn is_log(name: &str, args: &Value) -> bool {
    match name {
        "job" | "gpu" => true,
        "shell" => args["command"].as_str().is_some_and(|c| crate::facts::is_check(c) || crate::workload::heavy(c) || c.contains("tail ") || c.contains(".log")),
        _ => false,
    }
}

/// The files a call reads whole or in part (edit view), and the file it changes (edit replace or create).
fn viewed(name: &str, args: &Value) -> Vec<String> {
    if name != "edit" || args["operation"] != "view" {
        return vec![];
    }
    match args["paths"].as_array() {
        Some(list) => list.iter().filter_map(|i| i.as_str().or(i["path"].as_str()).map(str::to_string)).collect(),
        None => args["path"].as_str().map(str::to_string).into_iter().collect(),
    }
}
fn changed(name: &str, args: &Value) -> Option<String> {
    (name == "edit" && matches!(args["operation"].as_str(), Some("replace" | "create"))).then(|| args["path"].as_str().map(str::to_string)).flatten()
}

/// Rewrites what the model no longer needs, in steps after `from` that are older than the latest
/// `TOOL_KEEP_RECENT` results: reasoning of old steps (kept short, never removed: DeepSeek
/// requires it back), build and job logs that newer logs replace, and file views made stale by a
/// later change or a later view of the same file. In run 309 the median request carried 71k
/// tokens, much of it reasoning of earlier rounds and repeated build logs. Happens in batches of
/// `STALE_BATCH_CHARS` so the cached prefix stays stable between them. Returns the characters
/// reclaimed.
#[cfg(test)]
pub fn trim_stale(history: &mut [Value], from: usize) -> usize {
    trim_stale_except(history, from, &[])
}

pub fn trim_stale_except(history: &mut [Value], from: usize, open: &[usize]) -> usize {
    let calls = calls_by_id(history);
    let tools: Vec<usize> = (from..history.len()).filter(|&i| history[i]["role"] == "tool").collect();
    let Some(&cutoff) = tools.iter().rev().nth(TOOL_KEEP_RECENT.saturating_sub(1)) else { return 0 };
    let call_of = |m: &Value| m["tool_call_id"].as_str().and_then(|id| calls.get(id));
    let mut edits: Vec<(usize, String)> = Vec::new();
    let mut logs: Vec<usize> = Vec::new();
    let mut views: Vec<(usize, Vec<String>)> = Vec::new();
    for &i in &tools {
        if let Some((name, args)) = call_of(&history[i]) {
            if let Some(path) = changed(name, args) {
                edits.push((i, path));
            }
            if is_log(name, args) {
                logs.push(i);
            }
            let files = viewed(name, args);
            if !files.is_empty() {
                views.push((i, files));
            }
        }
    }
    let mut plan: Vec<(usize, &'static str, String)> = Vec::new();
    logs.retain(|i| !open.contains(i));
    let recent_logs: Vec<usize> = logs.iter().rev().take(LOGS_KEEP_RECENT).copied().collect();
    for &i in logs.iter().filter(|i| **i < cutoff && !recent_logs.contains(i)) {
        let text = history[i]["content"].as_str().unwrap_or_default();
        if text.chars().count() > LOG_KEEP_CHARS + 200 {
            let tail: String = text.chars().skip(text.chars().count() - LOG_KEEP_CHARS).collect();
            plan.push((i, "content", format!("[Older log: only its end is kept; newer runs of the build or job follow.]\n…{tail}")));
        }
    }
    for (i, files) in views.iter().filter(|(i, _)| *i < cutoff) {
        let stale = files.iter().all(|f| {
            edits.iter().any(|(j, p)| j > i && p == f) || views.iter().any(|(j, other)| j > i && other.contains(f))
        });
        let text = history[*i]["content"].as_str().unwrap_or_default();
        if stale && text.len() > 1500 {
            plan.push((*i, "content", format!("[Earlier view of {} removed: the file was changed or viewed again later. View the exact range you need.]", files.join(", "))));
        }
    }
    let assistants: Vec<usize> = (from..cutoff).filter(|&i| history[i]["role"] == "assistant").collect();
    for &i in assistants.iter().rev().skip(REASONING_KEEP_RECENT) {
        if let Some(text) = history[i]["reasoning_content"].as_str()
            && text.chars().count() > REASONING_KEEP_CHARS + 200
        {
            plan.push((i, "reasoning_content", head_tail(text, REASONING_KEEP_CHARS)));
        }
    }
    let reclaimed: usize = plan
        .iter()
        .map(|(i, field, new)| history[*i][*field].as_str().map_or(0, str::len).saturating_sub(new.len()))
        .sum();
    if reclaimed < STALE_BATCH_CHARS {
        return 0;
    }
    for (i, field, new) in plan {
        history[i][field] = json!(new);
    }
    reclaimed
}

/// Old reasoning leaves the request in batches of at least this size: every removal rewrites the
/// prompt from there on, and the provider then bills that part in full again.
const REASONING_BATCH_CHARS: usize = 30_000;

/// The request to send. Reasoning stays on the recent assistant steps, since models that think
/// with tools (DeepSeek) expect it back, and is removed before a user message once a whole batch
/// has gathered there. A user message in the middle of a run (every screenshot is one) changes
/// nothing by itself. The cut depends only on the messages before it, so it stays where it is as
/// the run grows and the provider's prefix cache keeps growing with it.
pub fn reasoning_in_batches(history: &[Value]) -> Vec<Value> {
    let (mut cut, mut gathered) = (0, 0);
    for (i, m) in history.iter().enumerate() {
        if m["role"] == "user" && gathered >= REASONING_BATCH_CHARS {
            (cut, gathered) = (i, 0);
        }
        gathered += m["reasoning_content"].as_str().map_or(0, str::len);
    }
    history
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let mut m = m.clone();
            if i < cut
                && let Some(o) = m.as_object_mut()
            {
                o.remove("reasoning_content");
            }
            m
        })
        .collect()
}

/// The request with no reasoning at all, for endpoints that refuse it in input messages.
pub fn without_reasoning(history: &[Value]) -> Vec<Value> {
    history
        .iter()
        .map(|m| {
            let mut m = m.clone();
            if let Some(o) = m.as_object_mut() {
                o.remove("reasoning_content");
            }
            m
        })
        .collect()
}

/// Whole steps to fold into a summary: from `start` up to the step that begins at least
/// `SUMMARY_KEEP` messages before the end. A step starts with an assistant message and owns the
/// tool results after it, so tool calls and results stay paired. None when too little to fold.
pub fn summary_span(history: &[Value], start: usize) -> Option<(usize, usize)> {
    let limit = history.len().checked_sub(SUMMARY_KEEP)?;
    if start >= limit || history[start]["role"] == "tool" {
        return None;
    }
    let end = (start + 1..=limit)
        .rev()
        .find(|&i| history[i]["role"] == "assistant")?;
    (end - start >= 6).then_some((start, end))
}

/// A plain-text log of the span: the summary's input, and the summary itself when that call fails.
pub fn digest(span: &[Value], max: usize) -> String {
    let mut out = String::new();
    for m in span {
        let role = m["role"].as_str().unwrap_or("user");
        let text = text_of(m);
        if text.starts_with(OPEN_PREFIX) {
            continue;
        }
        if text.starts_with(SUMMARY_PREFIX) {
            // The memory of all earlier folds: whole, or every fold forgets most of the last one.
            out.push_str(&format!("{}\n", head_tail(text.trim(), 16_000)));
        } else if !text.trim().is_empty() {
            out.push_str(&format!("{role}: {}\n", head_tail(text.trim(), 1200)));
        }
        for call in m["tool_calls"].as_array().into_iter().flatten() {
            out.push_str(&format!(
                "call {}: {}\n",
                call["function"]["name"].as_str().unwrap_or(""),
                one_line(call["function"]["arguments"].as_str().unwrap_or(""), 300)
            ));
        }
    }
    head_tail(&out, max)
}

/// Starts a file's text that a summary keeps, so the run goes on without reading it again.
pub const OPEN_PREFIX: &str = "[File still open, as you last read it; unchanged since]";

/// The words of a shell command that name files with an extension.
fn named_files(command: &str) -> Vec<String> {
    command
        .split(|c: char| c.is_whitespace() || "\"'`;|&()<>=,".contains(c))
        .filter_map(|w| {
            let base = w.rsplit('/').next()?;
            let (stem, ext) = base.rsplit_once('.')?;
            (!stem.is_empty() && !stem.contains('*') && (1..=6).contains(&ext.len()) && ext.chars().all(char::is_alphanumeric) && ext.chars().any(char::is_alphabetic)).then(|| base.to_string())
        })
        .collect()
}

/// The files a call shows, when showing files is what it does.
fn shows(name: &str, args: &Value) -> Vec<String> {
    let base = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
    match name {
        "edit" => viewed(name, args).iter().map(|p| base(p)).collect(),
        "file" if args["operation"] == "read" => args["source"].as_str().or(args["path"].as_str()).map(base).into_iter().collect(),
        "shell" => {
            let command = args["command"].as_str().unwrap_or("");
            command
                .split(['\n', ';', '&', '|'])
                .filter(|s| matches!(s.trim_start_matches(|c: char| c.is_whitespace() || c == '(' || c == '{').split_whitespace().next(), Some("cat" | "sed" | "head" | "tail" | "nl")))
                .flat_map(named_files)
                .filter(|f| !f.ends_with(".log"))
                .collect()
        }
        _ => vec![],
    }
}

/// Whether a call may have changed the file.
fn rewrites(name: &str, args: &Value, file: &str) -> bool {
    match name {
        "edit" => changed(name, args).is_some_and(|p| p.rsplit('/').next() == Some(file)),
        "file" => args["operation"] != "read" && args.to_string().contains(file),
        "shell" | "job" => {
            let c = args["command"].as_str().unwrap_or("");
            ["git checkout", "git apply", "git pull", "git merge", "git reset", "git stash", "patch "].iter().any(|w| c.contains(w))
                || c.contains(file)
                    && (["sed -i", "perl -pi", "perl -i", "tee ", "write", "'w'", "\"w\"", "mv ", "cp ", "rm ", "prettier", "--fix"].iter().any(|w| c.contains(w))
                        || c.match_indices('>').any(|(i, _)| c[i + 1..].trim_start_matches('>').split_whitespace().next().is_some_and(|t| t.contains(file))))
        }
        _ => false,
    }
}

/// The results from `from` on that hold the files the run works with, as they are now: the newest
/// reading of each, unchanged since, up to `max` characters. A fold keeps them, because a run
/// that loses its files reads them all again, fills up and is folded again.
pub fn open_files(history: &[Value], from: usize, max: usize) -> Vec<usize> {
    let calls = calls_by_id(history);
    let end = history.len().saturating_sub(SUMMARY_KEEP).max(from);
    let mut later: Vec<&(String, Value)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let (mut left, mut open) = (max, Vec::new());
    for i in (from..history.len()).rev() {
        let kept_before = text_of(&history[i]).strip_prefix(OPEN_PREFIX).and_then(|t| t.lines().next()).map(named_files);
        let call = history[i]["tool_call_id"].as_str().and_then(|id| calls.get(id));
        let files = kept_before.unwrap_or_else(|| call.map(|(n, a)| shows(n, a)).unwrap_or_default());
        let fresh = !files.is_empty() && !files.iter().any(|f| later.iter().any(|(n, a)| rewrites(n, a, f)));
        later.extend(call);
        if !fresh {
            continue;
        }
        let text = output_of(&history[i]);
        let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| l.len() > 12).collect();
        let new = lines.iter().filter(|l| !seen.contains(**l)).count();
        // Mostly in a newer reading already, or too short to matter.
        if text.len() < 400 || new * 10 < lines.len() * 3 {
            continue;
        }
        if i < end {
            if text.len() > left {
                continue;
            }
            left -= text.len();
            open.push(i);
        }
        seen.extend(lines.into_iter().map(str::to_string));
    }
    open.reverse();
    open
}

/// What a result says, without its JSON wrapping.
fn output_of(m: &Value) -> String {
    let text = text_of(m);
    let parsed: Option<Value> = (m["role"] == "tool").then(|| serde_json::from_str(&text).ok()).flatten();
    parsed.and_then(|v| ["output", "content", "text"].iter().find_map(|k| v[*k].as_str().map(str::to_string))).unwrap_or(text)
}

/// The kept files as messages for after the summary, each under the call that read it.
pub fn open_messages(history: &[Value], open: &[usize]) -> Vec<Value> {
    let calls = calls_by_id(history);
    open.iter()
        .map(|&i| {
            let Some((name, args)) = history[i]["tool_call_id"].as_str().and_then(|id| calls.get(id)) else {
                return history[i].clone();
            };
            let how = args["command"].as_str().map(str::to_string).unwrap_or_else(|| format!("{name} {}", shows(name, args).join(" ")));
            json!({"role":"user","content":format!("{OPEN_PREFIX} $ {}\n{}", one_line(&how, 600), output_of(&history[i]))})
        })
        .collect()
}

/// Replaces the span with the summary and the files kept open, keeping the owner's overrides
/// from it word for word.
pub fn fold(history: &mut Vec<Value>, (start, end): (usize, usize), summary: &str, files: Vec<Value>) {
    let kept: Vec<Value> = history[start..end]
        .iter()
        .filter(|m| m["role"] == "user" && text_of(m).starts_with(OVERRIDE_PREFIX))
        .cloned()
        .collect();
    let mut replacement = vec![json!({"role":"user","content":format!("{SUMMARY_PREFIX}\n{summary}")})];
    replacement.extend(files);
    replacement.extend(kept);
    history.splice(start..end, replacement);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(i: usize, output: &str) -> [Value; 2] {
        [
            json!({"role":"assistant","content":"","reasoning_content":format!("think {i}"),"tool_calls":[{"id":format!("c{i}"),"type":"function","function":{"name":"shell","arguments":format!("{{\"command\":\"ls {i}\"}}")}}]}),
            json!({"role":"tool","tool_call_id":format!("c{i}"),"content":output}),
        ]
    }

    #[test]
    fn old_chat_becomes_a_digest_and_recent_chat_stays_whole() {
        let chat: Vec<Value> = (0..30)
            .map(|i| json!({"role":if i % 2 == 0 {"user"} else {"assistant"},"content":format!("message {i}\n with   spaces")}))
            .collect();
        let short = recent_chat(chat.clone());
        assert_eq!(short.len(), CHAT_KEEP + 1);
        let digest = short[0]["content"].as_str().unwrap();
        assert!(digest.starts_with("[Earlier chat in short: 10 older messages."));
        assert!(digest.contains("- Owner: message 0 with spaces\n- You: message 1 with spaces"));
        assert_eq!(short[1], chat[10]);
        assert_eq!(recent_chat(chat[..5].to_vec()).len(), 5);
    }

    #[test]
    fn only_old_large_tool_output_is_shortened() {
        let big = "x".repeat(30_000);
        let mut history = vec![json!({"role":"system","content":"s"})];
        for i in 0..8 {
            history.extend(step(i, &big));
        }
        history.push(json!({"role":"tool","tool_call_id":"small","content":"ok"}));
        // Three old results wait: the prefix stays as sent, so the provider's cache still fits.
        let before = history.clone();
        assert_eq!(shorten_old_tool_output(&mut history), 0);
        assert_eq!(history, before);
        history.extend(step(8, &big));
        // A fourth: all are shortened in one go.
        assert_eq!(shorten_old_tool_output(&mut history), 4);
        let sizes: Vec<usize> = history
            .iter()
            .filter(|m| m["role"] == "tool")
            .map(|m| m["content"].as_str().unwrap().len())
            .collect();
        assert!(sizes[0] < 4200 && sizes[3] < 4200, "{sizes:?}");
        assert_eq!(&sizes[4..], &[30_000, 30_000, 30_000, 30_000, 2, 30_000]);
        assert!(history[2]["content"].as_str().unwrap().contains("26000 characters shortened"));
    }

    #[test]
    fn a_fold_keeps_the_newest_unchanged_reading_of_each_open_file() {
        let file = |name: &str, v: usize| (0..60).map(|l| format!("const {name}_{l} = value of version {v};")).collect::<Vec<_>>().join("\n");
        let mut history = vec![json!({"role":"system","content":"s"}), json!({"role":"user","content":"task"})];
        let mut n = 0;
        let mut call = |h: &mut Vec<Value>, name: &str, args: Value, out: String| {
            n += 1;
            h.push(json!({"role":"assistant","content":"","tool_calls":[{"id":format!("k{n}"),"type":"function","function":{"name":name,"arguments":args.to_string()}}]}));
            h.push(json!({"role":"tool","tool_call_id":format!("k{n}"),"content":json!({"output":out}).to_string()}));
        };
        let sh = |c: &str| json!({"command":c});
        call(&mut history, "shell", sh("cd /w; (cat hero.js | head -c 9000; echo) 2>&1; true"), file("hero", 1));
        call(&mut history, "shell", sh("cd /w; cat stage.js"), file("stage", 1));
        call(&mut history, "shell", sh("cd /w; cat lib.js; ls"), file("lib", 1));
        call(&mut history, "shell", sh("cd /w; sed -i s/1/2/ stage.js"), "ok".into());
        call(&mut history, "edit", json!({"operation":"view","path":"/w/engine.js"}), file("engine", 1));
        call(&mut history, "shell", sh("ls; (head -c 9000 hero.js; echo) 2>&1"), file("hero", 1));
        call(&mut history, "shell", sh("tail -40 build.log"), file("noise", 1));
        for i in 0..SUMMARY_KEEP {
            call(&mut history, "shell", sh(&format!("ls {i}")), "x".into());
        }
        let open = open_files(&history, 2, 100_000);
        let kept = open_messages(&history, &open);
        let all = kept.iter().map(text_of).collect::<Vec<_>>().join("\n");
        assert_eq!(kept.len(), 3, "{all}");
        assert!(all.contains("hero_5") && all.contains("lib_5") && all.contains("engine_5"), "{all}");
        assert!(!all.contains("stage_5") && !all.contains("noise_5"), "changed later, or a log");
        assert!(kept.iter().all(|m| text_of(m).starts_with(OPEN_PREFIX) && !text_of(m).contains("{\"output")));
        // The next fold carries them on, until one is changed; the last summary goes in whole.
        let span = (2, history.len() - SUMMARY_KEEP);
        fold(&mut history, span, &format!("Goal: film.\n{}THE END OF THE SUMMARY{}", "d".repeat(4000), "e".repeat(4000)), kept);
        call(&mut history, "shell", sh("cd /w; python3 -c \"open('lib.js','w').write('')\""), "ok".into());
        for i in 0..SUMMARY_KEEP {
            call(&mut history, "shell", sh(&format!("ls b{i}")), "x".into());
        }
        let again: String = open_messages(&history, &open_files(&history, 2, 100_000)).iter().map(text_of).collect();
        assert!(again.contains("hero_5") && again.contains("engine_5") && !again.contains("lib_5"));
        assert_eq!(again.matches(OPEN_PREFIX).count(), 2);
        let log = digest(&history[2..], 100_000);
        assert!(log.contains("THE END OF THE SUMMARY") && !log.contains("hero_5"));
        assert!(open_files(&history, 2, 100).is_empty(), "never more than its share");
    }

    /// Characters a prefix cache cannot serve over a run: per request, what follows the longest
    /// prefix it shares with the request before it.
    fn uncached(shorten: fn(&mut [Value]) -> usize) -> (usize, usize) {
        uncached_with(shorten, reasoning_in_batches)
    }

    /// The previous request shape: reasoning only on the latest step.
    fn latest_reasoning_only(history: &[Value]) -> Vec<Value> {
        let last = history.iter().rposition(|m| m["role"] == "assistant");
        history
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let mut m = m.clone();
                if Some(i) != last && let Some(o) = m.as_object_mut() {
                    o.remove("reasoning_content");
                }
                m
            })
            .collect()
    }

    fn uncached_with(shorten: fn(&mut [Value]) -> usize, request_of: fn(&[Value]) -> Vec<Value>) -> (usize, usize) {
        let sizes = [12_000, 3_000, 9_000, 600, 15_000, 5_000];
        let mut history = vec![json!({"role":"system","content":"s".repeat(30_000)}), json!({"role":"user","content":"task"})];
        let (mut previous, mut cold, mut sent) = (String::new(), 0, 0);
        for i in 0..60 {
            history.extend(step(i, &"x".repeat(sizes[i % sizes.len()])));
            shorten(&mut history);
            let request: String = request_of(&history).iter().map(|m| m.to_string()).collect();
            let shared = request.bytes().zip(previous.bytes()).take_while(|(a, b)| a == b).count();
            cold += request.len() - shared;
            sent += request.len();
            previous = request;
        }
        (cold, sent)
    }

    #[test]
    fn batched_shortening_keeps_the_prompt_prefix_cacheable() {
        fn every_step(history: &mut [Value]) -> usize {
            let tools: Vec<usize> = (0..history.len()).filter(|&i| history[i]["role"] == "tool").collect();
            for &i in tools.iter().rev().skip(TOOL_KEEP_RECENT) {
                if let Some(text) = history[i]["content"].as_str()
                    && text.chars().count() > TOOL_KEEP_CHARS
                {
                    history[i]["content"] = json!(head_tail(text, TOOL_KEEP_CHARS));
                }
            }
            0
        }
        let (old_cold, old_sent) = uncached(every_step);
        let (new_cold, new_sent) = uncached(shorten_old_tool_output);
        println!("benchmark context replay, 60 steps: uncached chars {old_cold} -> {new_cold}, sent chars {old_sent} -> {new_sent}");
        assert!(new_cold * 10 < old_cold * 7, "{old_cold} -> {new_cold}");
        assert!(new_sent < old_sent * 12 / 10, "{old_sent} -> {new_sent}");
    }

    /// A run-309-like step: long reasoning, then a build log, a view of a file that later
    /// changes, or the edit itself.
    fn work_step(i: usize) -> [Value; 2] {
        let (name, args, output) = match i % 4 {
            0 => ("job", json!({"operation":"status","id":format!("j{i}"),"wait":600}), "build line\n".repeat(900)),
            1 => ("edit", json!({"operation":"view","path":"/w/Zev.tsx","start":1,"end":300}), "code line\n".repeat(700)),
            2 => ("edit", json!({"operation":"replace","path":"/w/Zev.tsx"}), "replaced".to_string()),
            _ => ("shell", json!({"command":"git status"}), "clean".to_string()),
        };
        [
            json!({"role":"assistant","content":"","reasoning_content":format!("think {i} {}", "r".repeat(3500)),"tool_calls":[{"id":format!("w{i}"),"type":"function","function":{"name":name,"arguments":args.to_string()}}]}),
            json!({"role":"tool","tool_call_id":format!("w{i}"),"content":output}),
        ]
    }

    fn replay(trim: bool) -> (usize, usize, usize) {
        let mut history = vec![json!({"role":"system","content":"s".repeat(30_000)}), json!({"role":"user","content":"task"})];
        let (mut previous, mut cold, mut sent, mut last) = (String::new(), 0, 0, 0);
        for i in 0..80 {
            history.extend(work_step(i));
            shorten_old_tool_output(&mut history);
            if trim {
                trim_stale(&mut history, 2);
            }
            let request: String = reasoning_in_batches(&history).iter().map(|m| m.to_string()).collect();
            let shared = request.bytes().zip(previous.bytes()).take_while(|(a, b)| a == b).count();
            cold += request.len() - shared;
            sent += request.len();
            last = request.len();
            previous = request;
        }
        (cold, sent, last)
    }

    #[test]
    fn stale_logs_views_and_old_reasoning_leave_the_context_in_batches() {
        let (base_cold, base_sent, base_last) = replay(false);
        let (cold, sent, last) = replay(true);
        println!("trim replay, 80 steps: sent {base_sent} -> {sent}, last request {base_last} -> {last}, uncached {base_cold} -> {cold}");
        assert!(sent * 10 < base_sent * 6, "at least 40% fewer characters sent: {base_sent} -> {sent}");
        assert!(last * 10 < base_last * 5, "the late requests are less than half: {base_last} -> {last}");
        assert!(cold < base_cold * 2, "batches keep the cache useful: {base_cold} -> {cold}");
        // Reasoning is shortened, never removed, and the latest steps stay whole.
        let mut history = vec![json!({"role":"user","content":"task"})];
        for i in 0..80 {
            history.extend(work_step(i));
        }
        assert!(trim_stale(&mut history, 1) > 0);
        assert!(history.iter().filter(|m| m["role"] == "assistant").all(|m| m["reasoning_content"].as_str().is_some_and(|r| !r.is_empty())));
        assert!(history[history.len() - 2]["reasoning_content"].as_str().unwrap().len() > 3500);
        let stale_view = history.iter().find(|m| m["role"] == "tool" && m["tool_call_id"] == "w1").unwrap();
        assert!(stale_view["content"].as_str().unwrap().starts_with("[Earlier view of /w/Zev.tsx removed"));
    }

    #[test]
    fn reasoning_of_the_current_turn_is_sent_the_same_way_every_round() {
        let mut history = vec![json!({"role":"user","content":"go"})];
        history.extend(step(1, "a"));
        history.push(json!({"role":"user","content":"[Summary of earlier work in this run] ..."}));
        history.extend(step(2, "b"));
        history.extend(step(3, "c"));
        let sent = reasoning_in_batches(&history);
        assert_eq!(sent[1]["reasoning_content"], "think 1", "a little old reasoning stays: removing it would cost more");
        assert_eq!(sent[4]["reasoning_content"], "think 2");
        assert_eq!(sent[6]["reasoning_content"], "think 3");
        assert_eq!(history[1]["reasoning_content"], "think 1", "the stored history is untouched");
        // The next round renders every earlier message identically: the cached prefix grows.
        let before: Vec<String> = sent.iter().map(Value::to_string).collect();
        history.extend(step(4, "d"));
        let after: Vec<String> = reasoning_in_batches(&history).iter().map(Value::to_string).collect();
        assert_eq!(&after[..before.len()], &before[..]);
    }

    #[test]
    fn ab_the_stable_reasoning_request_leaves_far_less_uncached() {
        let (old_cold, _) = uncached_with(shorten_old_tool_output, latest_reasoning_only);
        let (new_cold, new_sent) = uncached_with(shorten_old_tool_output, reasoning_in_batches);
        println!("A/B reasoning, 60 steps: uncached chars {old_cold} (latest only) -> {new_cold} (current turn), sent {new_sent}");
        assert!(new_cold < old_cold, "{old_cold} -> {new_cold}");
    }

    #[test]
    fn runtime_notes_ride_in_the_latest_tool_result() {
        let mut history = vec![json!({"role":"user","content":"go"})];
        history.extend(step(1, "result"));
        note(&mut history, "No file has changed for several minutes.");
        assert_eq!(history.len(), 3, "no new user message");
        assert_eq!(history[2]["content"], "result\n\n[Runtime note] No file has changed for several minutes.");
        history.push(json!({"role":"assistant","content":"ok"}));
        note(&mut history, "x");
        assert_eq!(history.last().unwrap()["role"], "user");
    }

    #[test]
    fn summaries_of_run_303_written_as_tool_calls_are_rejected() {
        let garbage = "\n\n<｜DSML｜ calls>\n<｜DSML｜ invoke name=\"shell\">\n<｜DSML｜ parameter name=\"command\" string=\"true\">cd /outputs/work/Acme && ls scripts/</｜DSML｜ parameter>\n</｜DSML｜ invoke>\n</｜DSML｜ calls>";
        assert!(!valid_summary(garbage));
        assert!(!valid_summary("Fix the Zev themes slider (task inferred from branch name)"));
        assert!(valid_summary("Goal: fix the 5 Zev sidebar bugs in Acme.\nDone: root cause #1 at Zev.tsx:838.\nNext: edit turn.ts."));
        let input = summary_input("Zev, Acme ke dashboard wale 5 masle...", Some("Plan: x\n1. [done] Root cause"), "[Run facts] - Files changed: turn.ts", Some(" M api/src/lib/zev/turn.ts"), "assistant: ...");
        for want in ["## Owner's task (verbatim)\nZev, Acme", "## Plan", "Files changed: turn.ts", "M api/src/lib/zev/turn.ts", "## Work log to fold"] {
            assert!(input.contains(want), "{want}");
        }
    }

    #[test]
    fn summaries_fold_whole_steps_and_keep_owner_overrides() {
        let mut history = vec![
            json!({"role":"system","content":"s"}),
            json!({"role":"user","content":"task"}),
        ];
        for i in 0..10 {
            history.extend(step(i, &format!("result {i}")));
            if i == 3 {
                history.push(json!({"role":"user","content":format!("{OVERRIDE_PREFIX}: review band, PR banao")}));
            }
        }
        assert_eq!(summary_span(&history, history.len() - 3), None);
        let span = summary_span(&history, 2).unwrap();
        assert_eq!(history[span.1]["role"], "assistant");
        assert!(history.len() - span.1 >= SUMMARY_KEEP);
        let log = digest(&history[span.0..span.1], 10_000);
        assert!(log.contains("call shell: {\"command\":\"ls 0\"}") && log.contains("tool: result 0"));
        let before = history.len();
        fold(&mut history, span, "Goal: fix. Next: PR.", vec![]);
        assert_eq!(history[2]["content"], format!("{SUMMARY_PREFIX}\nGoal: fix. Next: PR."));
        assert!(history[3]["content"].as_str().unwrap().starts_with(OVERRIDE_PREFIX));
        assert_eq!(history[4]["role"], "assistant");
        assert!(history.len() < before);
        for (i, m) in history.iter().enumerate() {
            if m["role"] == "tool" {
                let id = &m["tool_call_id"];
                let owner = history[..i].iter().rev().find(|p| p["role"] == "assistant").unwrap();
                assert_eq!(&owner["tool_calls"][0]["id"], id, "tool results stay with their call");
            }
        }
    }

    #[test]
    fn recent_chat_window_anchors_prefix_for_cache_reuse() {
        let msgs: Vec<(i64, Value)> = (1..=25)
            .map(|i| (i * 10, json!({"role": if i % 2 == 0 { "assistant" } else { "user" }, "content": format!("msg {i}")})))
            .collect();
        // Messages 16..=23 all anchor at index 8 (msg 9), so consecutive turns extend the exact same prefix!
        let (w16, n16) = recent_chat_window(msgs[..16].to_vec(), 8);
        let (w17, n17) = recent_chat_window(msgs[..17].to_vec(), 8);
        let (w20, n20) = recent_chat_window(msgs[..20].to_vec(), 8);
        assert!(n16.is_none() && n17.is_none() && n20.is_none(), "must not emit dynamic system prompt notes");
        assert_eq!(w16[0]["content"], "msg 9");
        assert_eq!(w17[0]["content"], "msg 9");
        assert_eq!(w20[0]["content"], "msg 9");
        assert!(w17.starts_with(&w16), "turn 17 must extend turn 16 prefix");
        assert!(w20.starts_with(&w17), "turn 20 must extend turn 17 prefix");
        assert_eq!(w20.len(), 12);

        // At message 24, window advances cleanly in one batch to index 16 (msg 17).
        let (w24, _) = recent_chat_window(msgs[..24].to_vec(), 8);
        let (w25, _) = recent_chat_window(msgs[..25].to_vec(), 8);
        assert_eq!(w24[0]["content"], "msg 17");
        assert_eq!(w24.len(), 8);
        assert!(w25.starts_with(&w24), "turn 25 must extend turn 24 prefix");

        let (small, small_note) = recent_chat_window(msgs[..5].to_vec(), 8);
        assert_eq!(small.len(), 5);
        assert!(small_note.is_none());
    }

    #[test]
    fn a_screenshot_in_the_middle_of_a_run_keeps_the_prompt_prefix() {
        let render = |h: &[Value]| reasoning_in_batches(h).iter().map(|m| m.to_string()).collect::<Vec<_>>();
        let mut history = vec![json!({"role":"system","content":"s"}), json!({"role":"user","content":"task"})];
        let (mut before, mut rewrites) = (render(&history), 0);
        for i in 0..210 {
            history.push(json!({"role":"assistant","content":"","reasoning_content":"r".repeat(600),"tool_calls":[{"id":format!("c{i}")}]}));
            history.push(json!({"role":"tool","tool_call_id":format!("c{i}"),"content":"ok"}));
            history.push(json!({"role":"user","content":"Images from the tool results above."}));
            let now = render(&history);
            rewrites += usize::from(!now.starts_with(&before));
            before = now;
        }
        assert!((1..=4).contains(&rewrites), "{rewrites} rewrites in 210 screenshots");
        assert!(before.concat().len() < 200 * 600, "old reasoning still leaves");
        assert!(reasoning_in_batches(&history).iter().rev().take(3).any(|m| m.get("reasoning_content").is_some()));
    }
}
