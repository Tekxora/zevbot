//! Sub-agents inside a bot (ADR 0049). The main bot only talks to the owner; every piece of
//! work runs in a sub-agent of its own, with the bot's model, tools, chat and memory, and
//! answers in the chat itself when it is done. Read-only helpers of `investigate`, video
//! renders and host jobs (deploys) show here too, so the owner sees every piece of work that
//! is running, with its real progress.
//!
//! The live list is in memory: only running agents are shown, and an agent leaves the list
//! the moment it ends. Each worker also gets one row in `agent_tasks` (added, never altered),
//! so what a worker did is kept after it ends. Nothing here deletes chat, memory or settings.
//!
//! The bot's reply to one message (`broker::talk`) is kept here too, as kind "talk": it is part
//! of the conversation, so it is never listed, but Stop ends it with the rest.
use crate::runner::App;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Workers one bot may run at once; more of them wait for a free place.
pub const WORKERS_PER_BOT: usize = 4;
/// Workers across all bots at once (each is one more model session).
pub const WORKERS_TOTAL: usize = 8;
const TITLE_CHARS: usize = 120;
const STEP_CHARS: usize = 160;

/// On unless `ZEV_AGENTS=off`: then each message is a run of the bot itself, one at a time.
pub fn enabled() -> bool {
    crate::env("ZEV_AGENTS", "on") != "off"
}

pub fn init(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS agent_tasks (
           id TEXT PRIMARY KEY,
           bot_id TEXT NOT NULL,
           kind TEXT NOT NULL,
           title TEXT NOT NULL,
           brief TEXT NOT NULL DEFAULT '',
           status TEXT NOT NULL,
           summary TEXT,
           rounds INTEGER NOT NULL DEFAULT 0,
           created_at INTEGER NOT NULL,
           finished_at INTEGER
         );
         CREATE INDEX IF NOT EXISTS agent_tasks_bot ON agent_tasks(bot_id, created_at);",
    )?;
    let has_message: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('agent_tasks') WHERE name = 'message_id')",
        [],
        |row| row.get(0),
    )?;
    if !has_message {
        c.execute_batch("ALTER TABLE agent_tasks ADD COLUMN message_id INTEGER")?;
    }
    Ok(())
}

/// A worker a restart cut off, with enough to start it again.
pub struct Cut {
    #[allow(dead_code)]
    pub id: String,
    pub bot: String,
    pub title: String,
    pub brief: String,
    pub message_id: Option<i64>,
    pub created_at: i64,
}

tokio::task_local! {
    /// The sub-agent or side reply this code runs for; unset in a bot's main run.
    static LANE: String;
}

/// The work this code belongs to: a sub-agent's or side reply's id, None for the main run.
pub fn lane() -> Option<String> {
    LANE.try_with(Clone::clone).ok()
}

pub async fn in_lane<T>(id: &str, work: impl Future<Output = T>) -> T {
    LANE.scope(id.to_string(), work).await
}

/// `in_lane` for a task split off from work that may be a sub-agent's or the main run's.
pub async fn in_same_lane<T>(lane: Option<String>, work: impl Future<Output = T>) -> T {
    match lane {
        Some(id) => in_lane(&id, work).await,
        None => work.await,
    }
}

struct Live {
    id: String,
    bot: String,
    /// worker, helper, render, job, or talk (a side reply; never listed).
    kind: &'static str,
    title: String,
    step: String,
    started: Instant,
    started_at: i64,
    done: Option<u64>,
    total: Option<u64>,
    unit: Option<String>,
    left: Option<u64>,
    /// Started, but every place is taken: it begins when one is free.
    waiting: bool,
    abort: Option<tokio::task::AbortHandle>,
    /// A worker's system prompt, so a stop can close its model session.
    system: Option<String>,
}

static LIVE: Mutex<Vec<Live>> = Mutex::new(Vec::new());

fn live() -> std::sync::MutexGuard<'static, Vec<Live>> {
    LIVE.lock().unwrap_or_else(|e| e.into_inner())
}

fn short(text: &str, max: usize) -> String {
    let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= max {
        t
    } else {
        format!("{}…", t.chars().take(max - 1).collect::<String>())
    }
}

fn view(a: &Live) -> Value {
    let elapsed = a.started.elapsed().as_secs();
    json!({
        "id": a.id,
        "botId": a.bot,
        "kind": a.kind,
        "title": a.title,
        "step": a.step,
        "startedAt": a.started_at,
        "elapsed": elapsed,
        "done": a.done,
        "total": a.total,
        "unit": a.unit,
        "left": a.left,
        "canStop": a.kind == "worker",
    })
}

/// What is running, for one bot or all of them: sub-agents, renders, and host jobs.
pub fn list(bot: Option<&str>) -> Vec<Value> {
    let mut out: Vec<Value> = live()
        .iter()
        .filter(|a| a.kind != "talk" && bot.is_none_or(|b| a.bot == b))
        .map(view)
        .collect();
    let bots: Vec<String> = match bot {
        Some(b) => vec![b.to_string()],
        None => crate::hostjobs::bots_running(),
    };
    for b in bots {
        for p in crate::hostjobs::running(&b) {
            out.push(json!({
                "id": format!("host-{}", short(&p.label, 40)),
                "botId": b,
                "kind": "job",
                "title": p.label,
                "step": p.step.clone().unwrap_or_default(),
                "elapsed": p.elapsed,
                "left": p.left,
                "canStop": false,
            }));
        }
    }
    out
}

/// The list the owner sees: the bot's main work first, then everything running beside it.
pub fn board(app: &App, bot: Option<&str>) -> Vec<Value> {
    let mut out = app.main_work(bot);
    out.extend(list(bot));
    out
}

/// Every few seconds while anything runs, sends each affected bot's list again, so time,
/// host jobs (deploys, builds) and the empty list after the last one ends reach the apps.
pub fn start_ticker(app: std::sync::Arc<App>) {
    tokio::spawn(async move {
        let mut last: Vec<String> = vec![];
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            let mut now: Vec<String> = live().iter().map(|a| a.bot.clone()).collect();
            now.extend(crate::hostjobs::bots_running());
            now.extend(app.running_bots());
            now.sort();
            now.dedup();
            for bot in now.iter().chain(last.iter().filter(|b| !now.contains(b))) {
                push(&app, bot);
            }
            last = now;
        }
    });
}

fn push(app: &App, bot: &str) {
    app.send(json!({"type": "agents", "botId": bot, "agents": board(app, Some(bot))}));
}

/// A new running agent; returns its id.
pub fn begin(app: &App, bot: &str, kind: &'static str, title: &str) -> String {
    let id = format!("a{}", crate::short_id());
    live().push(Live {
        id: id.clone(),
        bot: bot.into(),
        kind,
        title: short(title, TITLE_CHARS),
        step: String::new(),
        started: Instant::now(),
        started_at: crate::db::now(),
        done: None,
        total: None,
        unit: None,
        left: None,
        waiting: false,
        abort: None,
        system: None,
    });
    push(app, bot);
    id
}

fn with<T>(id: &str, f: impl FnOnce(&mut Live) -> T) -> Option<(String, T)> {
    let mut list = live();
    let a = list.iter_mut().find(|a| a.id == id)?;
    let out = f(a);
    Some((a.bot.clone(), out))
}

/// What the agent is doing now, in a few words.
pub fn step(app: &App, id: &str, text: &str) {
    if let Some((bot, changed)) = with(id, |a| {
        let s = short(text, STEP_CHARS);
        let changed = a.step != s;
        a.step = s;
        changed
    }) && changed
    {
        push(app, &bot);
    }
}

/// Lets a new worker begin once the bot and the server have a free place, oldest first.
pub async fn admit(app: &App, id: &str) {
    with(id, |a| a.waiting = true);
    loop {
        let free = {
            let mut list = live();
            let Some(i) = list.iter().position(|a| a.id == id) else { return };
            let bot = list[i].bot.clone();
            let busy = |b: Option<&str>| list.iter().filter(|a| a.kind == "worker" && !a.waiting && b.is_none_or(|b| a.bot == b)).count();
            let first = !list[..i].iter().any(|a| a.waiting && a.bot == bot);
            let free = first && busy(Some(&bot)) < WORKERS_PER_BOT && busy(None) < WORKERS_TOTAL;
            if free {
                list[i].waiting = false;
            }
            free
        };
        if free {
            return;
        }
        step(app, id, "Waiting for a free place");
        tokio::time::sleep(Duration::from_millis(if cfg!(test) { 20 } else { 1000 })).await;
    }
}

/// Measured progress: `done` of `total` `unit` (frames, segments), and seconds left.
pub fn progress(app: &App, id: &str, done: u64, total: u64, unit: &str, left: Option<u64>) {
    if let Some((bot, ())) = with(id, |a| {
        a.done = Some(done.min(total));
        a.total = Some(total);
        a.unit = Some(unit.into());
        a.left = left;
    }) {
        push(app, &bot);
    }
}

/// A new phase starts without the last one's bar.
fn clear_progress(id: &str) {
    with(id, |a| (a.done, a.total, a.unit, a.left) = (None, None, None, None));
}

pub fn set_system(id: &str, system: &str) {
    with(id, |a| a.system = Some(system.to_string()));
}

pub fn set_abort(id: &str, handle: tokio::task::AbortHandle) {
    with(id, |a| a.abort = Some(handle));
}

/// The agent ended: it leaves the list at once.
pub fn end(app: &App, id: &str) {
    let removed = {
        let mut list = live();
        list.iter().position(|a| a.id == id).map(|i| list.remove(i))
    };
    if let Some(a) = removed {
        if matches!(a.kind, "worker" | "talk") {
            release_browser(&a.bot, id);
            app.close_lane(&a.bot, id);
        }
        push(app, &a.bot);
    }
}

/// Sub-agents that wait on something else than their own work: a card for the owner, a free
/// place, or the browser.
pub fn waiting(app: &App) -> Vec<String> {
    let list: Vec<(String, String, bool)> = live().iter().filter(|a| a.kind == "worker").map(|a| (a.id.clone(), a.bot.clone(), a.waiting || a.step == BROWSER_BUSY)).collect();
    list.into_iter().filter(|(id, bot, w)| *w || app.waits_for_owner(bot, id)).map(|(id, ..)| id).collect()
}

pub fn is_live(id: &str) -> bool {
    live().iter().any(|a| a.id == id)
}

/// Whether the approval card belongs to a sub-agent that still works, so the end of the main
/// run leaves it open.
pub fn owns_card(question: &Value) -> bool {
    question["lane"].as_str().is_some_and(is_live)
}

// The browser, one piece of work at a time.

/// Kept by the main run between its steps for this long; after that a waiting sub-agent may
/// use the browser.
const BROWSER_IDLE: Duration = Duration::from_secs(180);
/// How long a browser step waits for other work of the same bot to finish with the browser.
const BROWSER_WAIT: Duration = if cfg!(test) { Duration::from_millis(300) } else { Duration::from_secs(20 * 60) };
const MAIN: &str = "main";
const BROWSER_BUSY: &str = "Waiting for the browser";

struct Hold {
    lane: String,
    used: Instant,
    /// Steps running right now.
    busy: usize,
    /// Work that lost the browser since its last step: its tab may no longer be in front.
    lost: Vec<String>,
}

static BROWSERS: Mutex<Option<HashMap<String, Hold>>> = Mutex::new(None);

fn browsers<T>(f: impl FnOnce(&mut HashMap<String, Hold>) -> T) -> T {
    f(BROWSERS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new))
}

/// One browser step; dropping it lets go after the step (or when the work is stopped in it).
pub struct BrowserStep {
    bot: String,
    lane: String,
}

impl Drop for BrowserStep {
    fn drop(&mut self) {
        browsers(|all| {
            if let Some(h) = all.get_mut(&self.bot).filter(|h| h.lane == self.lane) {
                h.busy = h.busy.saturating_sub(1);
                h.used = Instant::now();
            }
        });
    }
}

pub const BROWSER_MOVED: &str = "Other work of yours used this browser since your last step, so a different tab is probably in front. This step was not run. List the tabs, switch to yours, then repeat it.";

/// Takes the bot's browser for one step, waiting while other work of the same bot uses it, so
/// two tasks never click in each other's pages.
pub async fn browser_step(app: &App, bot: &str) -> Result<BrowserStep, String> {
    let lane = lane().unwrap_or_else(|| MAIN.into());
    let started = Instant::now();
    loop {
        let taken = browsers(|all| {
            let h = all.entry(bot.into()).or_insert_with(|| Hold { lane: lane.clone(), used: Instant::now(), busy: 0, lost: vec![] });
            if h.lane != lane {
                if !h.lane.is_empty() && (h.busy > 0 || h.used.elapsed() < BROWSER_IDLE) {
                    return None;
                }
                let before = std::mem::replace(&mut h.lane, lane.clone());
                if !before.is_empty() && !h.lost.contains(&before) {
                    h.lost.push(before);
                }
            }
            h.used = Instant::now();
            if let Some(i) = h.lost.iter().position(|l| *l == lane) {
                h.lost.remove(i);
                return Some(Err(BROWSER_MOVED.to_string()));
            }
            h.busy += 1;
            Some(Ok(BrowserStep { bot: bot.into(), lane: lane.clone() }))
        });
        if let Some(out) = taken {
            return out;
        }
        if started.elapsed() >= BROWSER_WAIT {
            return Err("Other work of yours is still using the browser. Do the steps that do not need it, or report what is left.".into());
        }
        step(app, &lane, BROWSER_BUSY);
        tokio::time::sleep(Duration::from_millis(if cfg!(test) { 20 } else { 1000 })).await;
    }
}

/// The work is over: its browser is free at once.
pub fn release_browser(bot: &str, lane: &str) {
    browsers(|all| {
        if let Some(h) = all.get_mut(bot) {
            h.lost.retain(|l| l != lane);
            if h.lane == lane {
                h.busy = 0;
                h.lane = String::new();
            }
        }
    });
}

pub fn release_main_browser(bot: &str) {
    release_browser(bot, MAIN);
}

/// Stops a worker or a side reply; true when one was running under this id (and bot, when given).
pub fn stop(app: &App, id: &str, bot: Option<&str>) -> bool {
    let found = {
        let list = live();
        list.iter()
            .find(|a| a.id == id && matches!(a.kind, "worker" | "talk") && bot.is_none_or(|b| a.bot == b))
            .map(|a| (a.abort.clone(), a.system.clone()))
    };
    let Some((abort, system)) = found else {
        return false;
    };
    if let Some(h) = abort {
        h.abort();
    }
    if let Some(system) = system {
        crate::adapters::claude_session::close_sub_agent(&[
            json!({"role":"system","content":system}),
        ]);
    }
    crate::gpu::stop_lane(id);
    finish_row(app, id, "stopped", "Stopped before it finished.");
    end(app, id);
    true
}

/// Stops the replies a bot is writing.
pub fn stop_talks(app: &App, bot: &str) {
    let ids: Vec<String> = live().iter().filter(|a| a.kind == "talk" && a.bot == bot).map(|a| a.id.clone()).collect();
    for id in ids {
        stop(app, &id, Some(bot));
    }
}

pub fn workers(bot: Option<&str>) -> usize {
    live()
        .iter()
        .filter(|a| a.kind == "worker" && bot.is_none_or(|b| a.bot == b))
        .count()
}

/// A worker or side reply of this bot is running: its approval cards count as live work.
pub fn working(bot: &str) -> bool {
    live().iter().any(|a| matches!(a.kind, "worker" | "talk") && a.bot == bot)
}

/// The bot's running workers as (id, title), oldest first.
pub fn running(bot: &str) -> Vec<(String, String)> {
    live().iter().filter(|a| a.kind == "worker" && a.bot == bot).map(|a| (a.id.clone(), a.title.clone())).collect()
}

pub fn add_row(app: &App, id: &str, bot: &str, title: &str, brief: &str, message_id: i64) {
    let _ = app.db.conn().execute(
        "INSERT OR IGNORE INTO agent_tasks (id, bot_id, kind, title, brief, status, created_at, message_id) VALUES (?1, ?2, 'worker', ?3, ?4, 'running', ?5, ?6)",
        rusqlite::params![id, bot, title, brief, crate::db::now(), message_id],
    );
}

pub fn finish_row(app: &App, id: &str, status: &str, summary: &str) {
    let _ = app.db.conn().execute(
        "UPDATE agent_tasks SET status = ?1, summary = ?2, finished_at = ?3 WHERE id = ?4 AND status = 'running'",
        rusqlite::params![status, summary.chars().take(20_000).collect::<String>(), crate::db::now(), id],
    );
}

/// Recent worker tasks of a bot, newest first.
pub fn recent(app: &App, bot: &str, limit: i64) -> Vec<Value> {
    let c = app.db.conn();
    let Ok(mut s) = c.prepare("SELECT id, title, status, summary, rounds, created_at, finished_at FROM agent_tasks WHERE bot_id = ?1 ORDER BY created_at DESC LIMIT ?2") else {
        return vec![];
    };
    s.query_map(rusqlite::params![bot, limit], |r| {
        Ok(json!({
            "id": r.get::<_, String>(0)?,
            "title": r.get::<_, String>(1)?,
            "status": r.get::<_, String>(2)?,
            "summary": r.get::<_, Option<String>>(3)?.map(|s| short(&s, 600)),
            "rounds": r.get::<_, i64>(4)?,
            "createdAt": r.get::<_, i64>(5)?,
            "finishedAt": r.get::<_, Option<i64>>(6)?,
        }))
    })
    .map(|rows| rows.flatten().collect())
    .unwrap_or_default()
}

/// After a restart: workers that were running when the server stopped are marked stopped.
/// Returns them so recover can resume safe work or tell the owner.
pub fn settle(app: &App) -> Vec<Cut> {
    let cut: Vec<Cut> = {
        let c = app.db.conn();
        c.prepare("SELECT id, bot_id, title, brief, message_id, created_at FROM agent_tasks WHERE status = 'running' ORDER BY created_at")
            .and_then(|mut s| {
                s.query_map([], |r| {
                    Ok(Cut {
                        id: r.get(0)?,
                        bot: r.get(1)?,
                        title: r.get(2)?,
                        brief: r.get(3)?,
                        message_id: r.get(4)?,
                        created_at: r.get(5)?,
                    })
                })?
                .collect()
            })
            .unwrap_or_default()
    };
    let _ = app.db.conn().execute(
        "UPDATE agent_tasks SET status = 'stopped', summary = COALESCE(summary, 'Stopped by a server restart.'), finished_at = ?1 WHERE status = 'running'",
        [crate::db::now()],
    );
    cut
}

/// A running piece of work that leaves the list when it is dropped, on every return path.
pub struct Tracked {
    app: std::sync::Arc<App>,
    pub id: String,
    started: Instant,
}

impl Tracked {
    pub fn new(app: &std::sync::Arc<App>, bot: &str, kind: &'static str, title: &str) -> Self {
        Tracked {
            app: app.clone(),
            id: begin(app, bot, kind, title),
            started: Instant::now(),
        }
    }

    pub fn step(&self, text: &str) {
        step(&self.app, &self.id, text);
    }

    /// `done` of `total` in the current phase, and the share of the whole job done so far.
    pub fn progress(&self, done: u64, total: u64, unit: &str, share: f64) {
        let left = estimate_left(share, 1.0, self.started.elapsed().as_secs_f64());
        progress(&self.app, &self.id, done, total, unit, left);
    }
}

/// The same piece of work for a task beside its owner: it reports steps, and does not end it.
#[derive(Clone)]
pub struct Handle {
    app: std::sync::Arc<App>,
    id: String,
}

impl Tracked {
    pub fn handle(&self) -> Handle {
        Handle { app: self.app.clone(), id: self.id.clone() }
    }
}

impl Handle {
    pub fn step(&self, text: &str) {
        clear_progress(&self.id);
        step(&self.app, &self.id, text);
    }

    pub fn progress(&self, done: u64, total: u64, unit: &str, since: Instant) {
        let left = estimate_left(done as f64, total as f64, since.elapsed().as_secs_f64());
        progress(&self.app, &self.id, done, total, unit, left);
    }
}

impl Drop for Tracked {
    fn drop(&mut self) {
        end(&self.app, &self.id);
    }
}

/// Seconds left from the share done and the time spent, once there is enough to tell.
pub fn estimate_left(done: f64, total: f64, elapsed: f64) -> Option<u64> {
    if total <= 0.0 || done <= 0.0 || elapsed < 2.0 {
        return None;
    }
    let share = (done / total).clamp(0.0, 1.0);
    if share < 0.02 {
        return None;
    }
    Some(((elapsed / share) - elapsed).max(0.0).round() as u64)
}

/// ffmpeg's `-progress` output: the frame number and the time written so far, in seconds.
#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub struct FfProgress {
    pub frame: u64,
    pub seconds: f64,
}

impl FfProgress {
    /// Reads one `key=value` line; true at the end of a block (`progress=`).
    pub fn line(&mut self, line: &str) -> bool {
        let Some((k, v)) = line.trim().split_once('=') else {
            return false;
        };
        match k {
            "frame" => self.frame = v.trim().parse().unwrap_or(self.frame),
            "out_time_us" | "out_time_ms" => {
                if let Ok(us) = v.trim().parse::<i64>() {
                    self.seconds = (us.max(0) as f64) / 1_000_000.0;
                }
            }
            "progress" => return true,
            _ => {}
        }
        false
    }
}

/// Runs an ffmpeg command with `-progress pipe:1` added and reports each progress block.
/// Everything else matches `Command::output`: the exit status and stderr come back the same.
/// ffmpeg's global options that write progress to stdout; they go before the inputs.
pub const FFMPEG_PROGRESS: [&str; 3] = ["-progress", "pipe:1", "-nostats"];

/// Runs an ffmpeg command that was given `FFMPEG_PROGRESS`, calling `on` at each progress block.
pub async fn ffmpeg_tracked(
    cmd: &mut tokio::process::Command,
    mut on: impl FnMut(FfProgress) + Send,
) -> std::io::Result<std::process::Output> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
    cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn()?;
    let stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let err_task = tokio::spawn(async move {
        // Keep the tail: ffmpeg summaries sit at the end, and an unbounded log can OOM botd.
        const MAX: usize = 2 * 1024 * 1024;
        let mut buf = Vec::new();
        if let Some(e) = stderr.as_mut() {
            let mut chunk = [0u8; 8192];
            loop {
                match e.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.len() > MAX {
                            let drop = buf.len() - MAX;
                            buf.drain(..drop);
                        }
                    }
                }
            }
        }
        buf
    });
    if let Some(out) = stdout {
        let mut lines = BufReader::new(out).lines();
        let mut p = FfProgress::default();
        while let Ok(Some(line)) = lines.next_line().await {
            if p.line(&line) {
                on(p);
            }
        }
    }
    let status = child.wait().await?;
    let stderr = err_task.await.unwrap_or_default();
    Ok(std::process::Output {
        status,
        stdout: vec![],
        stderr,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffmpeg_progress_lines_are_read() {
        let mut p = FfProgress::default();
        assert!(!p.line("frame=120"));
        assert!(!p.line("out_time_us=2000000"));
        assert!(p.line("progress=continue"));
        assert_eq!(
            p,
            FfProgress {
                frame: 120,
                seconds: 2.0
            }
        );
        assert!(!p.line("garbage"));
        assert!(!p.line("frame=x"));
        assert_eq!(p.frame, 120);
    }

    #[test]
    fn time_left_needs_some_progress() {
        assert_eq!(estimate_left(0.0, 100.0, 10.0), None);
        assert_eq!(estimate_left(1.0, 100.0, 10.0), None);
        assert_eq!(estimate_left(50.0, 100.0, 10.0), Some(10));
        assert_eq!(estimate_left(25.0, 100.0, 30.0), Some(90));
        assert_eq!(estimate_left(100.0, 100.0, 30.0), Some(0));
    }

    #[test]
    fn running_list_holds_only_running_agents() {
        let dir = std::env::temp_dir().join(format!("zev-agents-{}", crate::short_id()));
        let db = crate::db::Db::open(std::path::Path::new(":memory:")).unwrap();
        let cfg = crate::runner::Config {
            data_dir: dir.join("private"),
            workspace: dir.join("work"),
            user_name: "Owner".into(),
            bin_dir: dir.join("bin"),
            api_url: "http://localhost".into(),
            bot_token: "test-token".into(),
            run_timeout: std::time::Duration::from_secs(60),
            default_harness: "pi".into(),
        };
        let app = crate::runner::App::new(db, cfg, None);
        let id = begin(&app, "agents-test-bot", "worker", "Check the reels");
        step(&app, &id, "Reading the files");
        progress(&app, &id, 30, 60, "frames", Some(12));
        let now = list(Some("agents-test-bot"));
        assert_eq!(now.len(), 1);
        assert_eq!(now[0]["step"], "Reading the files");
        assert_eq!(now[0]["done"], 30);
        assert_eq!(now[0]["canStop"], true);
        assert!(working("agents-test-bot"));
        end(&app, &id);
        assert!(list(Some("agents-test-bot")).is_empty());
        assert!(!working("agents-test-bot"));
    }
}
