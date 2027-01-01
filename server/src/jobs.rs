//! Background jobs in the bot's sandbox: long builds and test suites run while the agent loop
//! keeps working, and the loop tells the model when one finishes. Each job lives in
//! /tmp/zev-jobs/<id> (cmd, log, exit); the command is passed as base64, never as shell text.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};

const ROOT: &str = "/tmp/zev-jobs";
/// End of a job log returned by status, wait and the finish note.
const TAIL_BYTES: usize = 6000;
const NOTE_BYTES: usize = 3000;
pub const MAX_WAIT: u64 = 600;
/// A status call this soon after the last one on the same job waits this many seconds.
const SOON: Duration = Duration::from_secs(300);
const PATIENT_WAIT: u64 = 240;

/// Seconds a status call waits when the model gave none: the first look answers at once, one that
/// follows soon after is waiting, so it waits. A model that asked every two seconds took a minute
/// for hours and stopped healthy renders.
pub fn patience(id: &str, wait: Option<u64>) -> u64 {
    static ASKED: Mutex<BTreeMap<String, Instant>> = Mutex::new(BTreeMap::new());
    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    asked.retain(|_, t| t.elapsed() < SOON);
    let again = asked.insert(id.to_string(), Instant::now()).is_some();
    match wait {
        Some(w) if w > 0 => w.min(MAX_WAIT),
        _ if again => PATIENT_WAIT,
        _ => 0,
    }
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 24 && id.chars().all(|c| c.is_ascii_alphanumeric())
}

fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Starts `command` in `cwd` (default /workspace) detached from the call.
pub fn start_command(id: &str, command: &str, cwd: Option<&str>) -> String {
    let dir = format!("{ROOT}/{id}");
    format!(
        "mkdir -p {dir} && cd {cwd} && printf %s {b64} | base64 -d > {dir}/cmd && (nohup sh -c 'sh {dir}/cmd > {dir}/log 2>&1; echo $? > {dir}/exit.tmp; mv {dir}/exit.tmp {dir}/exit' > /dev/null 2>&1 < /dev/null &) && echo started",
        cwd = quoted(cwd.unwrap_or("/workspace")),
        b64 = STANDARD.encode(command),
    )
}

/// Waits up to `seconds` for the job to end (waking promptly via short polls), then prints its state and log tail.
pub fn status_command(id: &str, seconds: u64) -> String {
    let dir = format!("{ROOT}/{id}");
    let ticks = seconds.saturating_mul(2);
    format!(
        "[ -d {dir} ] || {{ echo STATE=unknown; exit 0; }}; i=0; while [ ! -f {dir}/exit ] && [ $i -lt {ticks} ]; do sleep 0.5 2>/dev/null || {{ sleep 1; i=$((i+1)); }}; i=$((i+1)); done; if [ -f {dir}/exit ]; then echo STATE=exit:$(cat {dir}/exit); else echo STATE=running; fi; echo ---; tail -c {TAIL_BYTES} {dir}/log 2>/dev/null"
    )
}

/// Waits up to `seconds` until ANY of the given background jobs finishes, waking promptly.
#[allow(dead_code)]
pub fn wait_any_command(ids: &[String], seconds: u64) -> String {
    let list = ids.join(" ");
    let ticks = seconds.saturating_mul(2);
    format!(
        "i=0; while [ $i -lt {ticks} ]; do for j in {list}; do [ -f {ROOT}/$j/exit ] && break 2; done; sleep 0.5 2>/dev/null || {{ sleep 1; i=$((i+1)); }}; i=$((i+1)); done; {}",
        finished_command(ids)
    )
}

/// One line per finished job among `ids`: "<id> <exit>", then a marker and its log end.
pub fn finished_command(ids: &[String]) -> String {
    let list = ids.join(" ");
    format!(
        "for j in {list}; do if [ -f {ROOT}/$j/exit ]; then echo \"@@JOB $j $(cat {ROOT}/$j/exit)\"; tail -c {NOTE_BYTES} {ROOT}/$j/log 2>/dev/null; echo; fi; done"
    )
}

fn body(out: &Value) -> &str {
    let text = out["output"].as_str().unwrap_or("");
    text.split_once('\n')
        .filter(|(first, _)| first.starts_with("Exit: "))
        .map(|(_, rest)| rest)
        .unwrap_or(text)
}

/// The status reply for the model.
pub fn status(id: &str, out: &Value) -> Value {
    let text = body(out);
    let (state, log) = text.split_once("\n---\n").unwrap_or((text, ""));
    let state = state.trim().trim_start_matches("STATE=");
    match state.strip_prefix("exit:") {
        Some(code) => {
            let code = code.trim().parse::<i64>().ok();
            json!({"id":id,"running":false,"exit":code,"passed":code==Some(0),"log":log})
        }
        None if state == "running" => json!({"id":id,"running":true,"log":log}),
        None => json!({"id":id,"error":"No such job; it may have ended with a computer restart"}),
    }
}

/// Finished jobs found by `finished_command`: (id, exit code, log end).
pub fn finished(out: &Value) -> Vec<(String, Option<i64>, String)> {
    let mut found = Vec::new();
    for part in body(out).split("@@JOB ").skip(1) {
        let (head, log) = part.split_once('\n').unwrap_or((part, ""));
        let mut words = head.split_whitespace();
        if let Some(id) = words.next().filter(|id| valid_id(id)) {
            found.push((id.to_string(), words.next().and_then(|c| c.parse().ok()), log.trim_end().to_string()));
        }
    }
    found
}

/// The note the loop adds when a background job ends.
pub fn note(id: &str, label: &str, exit: Option<i64>, log: &str) -> String {
    let outcome = match exit {
        Some(0) => "passed (exit 0)".to_string(),
        Some(c) => format!("FAILED (exit {c})"),
        None => "ended".to_string(),
    };
    format!("Background job {id} ({label}) finished: {outcome}. End of its log:\n{log}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(cmd: &str) -> Value {
        let out = std::process::Command::new("sh").args(["-c", cmd]).output().unwrap();
        json!({"output": format!("Exit: {}\n{}", out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout))})
    }

    #[test]
    fn asking_again_soon_waits() {
        let id = crate::short_id();
        assert_eq!(patience(&id, None), 0);
        assert_eq!(patience(&id, Some(0)), PATIENT_WAIT);
        assert_eq!(patience(&id, Some(9000)), MAX_WAIT);
        assert_eq!(patience(&crate::short_id(), Some(30)), 30);
    }

    #[test]
    fn a_background_job_runs_and_reports_once_finished() {
        let id = format!("t{}", crate::short_id());
        assert!(valid_id(&id) && !valid_id("../x") && !valid_id(""));
        let started = sh(&start_command(&id, "echo \"it's building\"; sleep 1; echo done; exit 3", Some("/tmp")));
        assert!(body(&started).contains("started"));
        let running = status(&id, &sh(&status_command(&id, 0)));
        assert_eq!(running["running"], true);
        let early = sh(&finished_command(std::slice::from_ref(&id)));
        assert!(finished(&early).is_empty(), "{early}");
        let ended = status(&id, &sh(&status_command(&id, 10)));
        assert_eq!(ended["exit"], 3);
        assert!(ended["log"].as_str().unwrap().contains("it's building\ndone"));
        let done = finished(&sh(&finished_command(&[id.clone(), "zzmissing".into()])));
        assert_eq!(done.len(), 1);
        assert_eq!((done[0].0.as_str(), done[0].1), (id.as_str(), Some(3)));
        assert!(note(&id, "tests", done[0].1, &done[0].2).contains("FAILED (exit 3)"));
        assert!(status("zzmissing", &sh(&status_command("zzmissing", 0)))["error"].is_string());
        let _ = std::fs::remove_dir_all(format!("{ROOT}/{id}"));
    }
}
