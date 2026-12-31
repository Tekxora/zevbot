//! The runs. Each bot does one thing at a time, in the order it was asked; this file keeps those
//! queues, tells the harness or the broker who the bot is, shows the owner what happens while it
//! works, and brings the answer to whoever asked.

use crate::adapters::{self, AbortReason, AgentEvent, RunInput};
use crate::busy::BusyReplies;
use crate::db::{Bot, BotPatch, Db, Message};
use crate::screen::{self, Screens};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, oneshot, watch};

/// The server's settings, fixed when it starts (see docs/configuration.md).
pub struct Config {
    /// What to call the owner.
    pub user_name: String,
    pub default_harness: String,
    /// Bots, memories, settings and the database.
    pub data_dir: PathBuf,
    /// Where bots without a sandbox of their own do their work.
    pub workspace: PathBuf,
    /// The folder `botctl` is in, and how it reaches this server.
    pub bin_dir: PathBuf,
    pub api_url: String,
    pub bot_token: String,
    /// The longest a single run may take; zero for no limit.
    pub run_timeout: Duration,
}

/// Told to every routine run: the owner is not watching, so sign-ins and handoffs never wait.
pub const UNATTENDED_NOTE: &str = "(Nobody is watching this run. Never wait for a sign-in, a handoff or an owner answer: if a step needs the owner, for example a Google sign-in, stop there, post one short note saying exactly what the owner must do, and finish.)";

struct Run {
    abort: watch::Sender<AbortReason>,
    status: String,
    draft: String,
    model: Option<String>,
    task: String,
    started: std::time::Instant,
    update: String,
    result: String,
    tool: String,
    steering: Vec<Message>,
    /// What the run has done so far, mirrored from the broker for status replies.
    facts: crate::facts::RunFacts,
    /// Last sign of life: a model token, a tool starting or finishing, a plan or status change.
    last_activity: std::time::Instant,
    /// When the action in progress started; None between actions.
    tool_since: Option<std::time::Instant>,
    /// A scheduled routine: nobody is watching, so nothing may wait for the owner.
    unattended: bool,
    /// Another bot gets this run's reply, not the owner.
    peer: bool,
    /// It is recording the bot's screen; only its own end finishes that recording.
    recording: bool,
}

impl Run {
    fn new(abort: watch::Sender<AbortReason>, task: &str, role: &str) -> Self {
        let now = std::time::Instant::now();
        Run {
            abort,
            status: "Thinking".into(),
            draft: String::new(),
            model: None,
            task: task.into(),
            started: now,
            update: String::new(),
            result: String::new(),
            tool: String::new(),
            steering: vec![],
            facts: Default::default(),
            last_activity: now,
            tool_since: None,
            unattended: role == "routine",
            peer: role == "peer",
            recording: false,
        }
    }

    /// A short label is the current step. A sentence is the model's note: it is kept for status
    /// questions, and the live line stays on the step that is running.
    fn note(&mut self, text: &str) {
        if crate::status::is_short_label(text) {
            self.status = text.into();
        }
        self.update = text.into();
    }

    fn act(&mut self, tool: String, status: String) {
        self.update = status.clone();
        self.status = status;
        self.tool_since = Some(std::time::Instant::now());
        self.tool = tool;
    }

    /// The live line: the short label of the current step.
    fn label(&self) -> String {
        if crate::status::is_short_label(&self.status) { self.status.clone() } else { "Working".into() }
    }
}

#[derive(Default)]
struct BotState {
    queue: VecDeque<Message>,
    draining: bool,
    active: bool,
    run: Option<Run>,
    /// The task running the current message, so a stalled run can be ended for certain.
    task: Option<tokio::task::AbortHandle>,
    /// Why the watchdog ended the current run, for the owner's message.
    ended: Option<&'static str>,
}

/// A run with no model or tool activity for this long has stalled (ZEV_STALL_MINUTES).
pub fn stall_after() -> Duration {
    let minutes = std::env::var("ZEV_STALL_MINUTES").ok().and_then(|v| v.parse::<u64>().ok()).filter(|m| *m > 0).unwrap_or(10);
    Duration::from_secs(minutes * 60)
}
/// One action may legitimately run this long (commands run up to an hour), plus a margin.
const ACTION_LIMIT: Duration = Duration::from_secs(65 * 60);
const STOP_GRACE: Duration = if cfg!(test) { Duration::from_millis(100) } else { Duration::from_secs(15) };
pub const STALLED_TEXT: &str = "I stopped this task: it showed no activity for {minutes} minutes. Work done so far is kept. Send it again if you still need it.";
pub const CRASHED_TEXT: &str = "This task stopped because of an internal error on the server. Work done so far is kept. Send it again if you still need it.";

/// Whether a run counts as stalled. Waiting for the owner never does.
pub fn is_stalled(idle: Duration, action: Option<Duration>, waiting_for_owner: bool, limit: Duration) -> bool {
    if waiting_for_owner {
        return false;
    }
    match action {
        Some(running) => running > ACTION_LIMIT.max(limit) && idle > limit,
        None => idle > limit,
    }
}

/// A routine run's chat output: only its last reply is posted, and nothing when that reply is
/// the quiet marker. Other runs post every reply at once.
pub struct RoutineReply {
    routine: bool,
    held: Option<String>,
}
impl RoutineReply {
    pub fn new(routine: bool) -> Self {
        Self { routine, held: None }
    }
    /// The reply to post now, if any.
    pub fn text(&mut self, t: String) -> Option<String> {
        if self.routine {
            self.held = Some(t);
            None
        } else {
            crate::team::clean(&t)
        }
    }
    /// The routine's one message, posted when the run ends.
    pub fn finish(&mut self) -> Option<String> {
        self.held.take().and_then(|t| crate::team::clean(&t))
    }
}

/// Files the owner gets in the chat itself (shared as a player, picture or download): a reply
/// names them by file name, never by their server path.
const SHARED_KINDS: &[&str] = &[
    "mp4", "mov", "m4v", "webm", "mp3", "m4a", "wav", "ogg", "png", "jpg", "jpeg", "gif", "webp", "pdf", "docx", "xlsx", "csv", "pptx", "zip",
];

/// Turns server paths to media and document files ("`/outputs/reels/tour/tour.mp4`") into
/// their file name ("tour.mp4"). Code paths stay as they are.
pub fn hide_file_paths(text: &str) -> String {
    let stop = |c: char| c.is_whitespace() || "`\"'()<>[]{},;".contains(c);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = ["/outputs/", "/workspace/"].iter().filter_map(|p| rest.find(p)).min() {
        let (before, from) = rest.split_at(at);
        let end = from.find(stop).unwrap_or(from.len());
        let path = from[..end].trim_end_matches(['.', ':', '!', '?']);
        let name = path.rsplit('/').next().unwrap_or(path);
        let kind = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
        let shared = kind.is_some_and(|k| SHARED_KINDS.contains(&k.as_str()));
        let starts_word = before.is_empty() || before.ends_with(stop);
        if shared && starts_word {
            // `path` as a code span becomes plain text.
            let ticked = before.ends_with('`') && from[path.len()..].starts_with('`');
            out.push_str(if ticked { &before[..before.len() - 1] } else { before });
            out.push_str(name);
            rest = &from[path.len() + usize::from(ticked)..];
        } else {
            out.push_str(before);
            out.push_str(&from[..end.max(1)]);
            rest = &from[end.max(1)..];
        }
    }
    out.push_str(rest);
    out
}

/// Night hours, local time: routine findings don't notify the owner's phone.
pub fn night(hour: u32) -> bool {
    !(8..23).contains(&hour)
}

/// Checks every 30 seconds for runs that stalled, and ends them like a failed run.
pub fn watch_runs(app: Arc<App>) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(30));
        loop {
            tick.tick().await;
            app.end_stalled(stall_after());
        }
    });
}

/// How an approval card ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Approval {
    Allowed,
    Denied,
    Expired,
}

#[derive(Clone, Copy)]
pub enum Action {
    Share,
    Replace,
    Delete,
    Command,
    App,
    Browser,
    Login,
    Database,
    /// A host (root) command that can change the server.
    Server,
    /// An action on the owner's own computer; Settings, Computer Control decides, never a card.
    Computer,
}

impl Action {
    pub fn key(self) -> &'static str {
        match self {
            Self::Share => "file_approval_policy",
            Self::Replace => "replace_approval_policy",
            Self::Delete => "delete_approval_policy",
            Self::Command => "command_approval_policy",
            Self::App => "app_approval_policy",
            Self::Browser => "browser_approval_policy",
            Self::Login => "login_approval_policy",
            Self::Database => "database_approval_policy",
            Self::Server => "server_change_approval",
            Self::Computer => "desktop_action_approval",
        }
    }

    fn kind(self) -> &'static str {
        match self {
            Self::Share => "share",
            Self::Replace => "replace",
            Self::Delete => "delete",
            Self::Command => "command",
            Self::App => "app",
            Self::Browser => "browser",
            Self::Login => "login",
            Self::Database => "database",
            Self::Server => "server",
            Self::Computer => "computer",
        }
    }
}

/// Everything the server shares between requests and runs.
pub struct App {
    pub cfg: Config,
    pub db: Db,
    /// Changes for every open page, as JSON.
    pub tx: broadcast::Sender<String>,
    /// The bots' displays; None on a server without them.
    pub screens: Option<Screens>,
    pub busy_replies: BusyReplies,
    /// Screen recordings Bots are making for videos.
    pub recordings: crate::recording::Recordings,
    bots: Mutex<HashMap<String, BotState>>,
    /// The runs of sub-agents, by their id (ADR 0049), with the bot each belongs to.
    lanes: Mutex<HashMap<String, (String, Run)>>,
    /// Who waits for the answer to a message: a teammate that asked, or a bot at its screen.
    waiters: Mutex<HashMap<i64, oneshot::Sender<String>>>,
    /// The sub-agent that asked a teammate, by the message it sent: the answer goes to it.
    asked_by: Mutex<HashMap<i64, String>>,
    /// Work done for another bot whose answer passes through a teammate first: the answer to
    /// this message goes on to that bot, not to the owner.
    on_behalf: Mutex<HashMap<i64, String>>,
    pub workspace_changes: Mutex<()>,
    approvals: Mutex<HashMap<i64, (Action, oneshot::Sender<bool>)>>,
    voice_calls: Mutex<HashMap<String, usize>>,
    closing: AtomicBool,
}

pub struct VoiceCallGuard {
    app: Arc<App>,
    bot_id: String,
}

impl Drop for VoiceCallGuard {
    fn drop(&mut self) {
        let mut vc = self.app.voice_calls.lock().unwrap();
        if let Some(count) = vc.get_mut(&self.bot_id) {
            if *count <= 1 {
                vc.remove(&self.bot_id);
            } else {
                *count -= 1;
            }
        }
    }
}

impl App {
    pub fn new(db: Db, cfg: Config, screens: Option<Screens>) -> Arc<App> {
        Arc::new(App {
            db,
            busy_replies: BusyReplies::new(),
            cfg,
            tx: broadcast::channel(1024).0,
            screens,
            recordings: Default::default(),
            bots: Mutex::default(),
            lanes: Mutex::default(),
            waiters: Mutex::default(),
            asked_by: Mutex::default(),
            on_behalf: Mutex::default(),
            approvals: Mutex::default(),
            voice_calls: Mutex::default(),
            workspace_changes: Mutex::default(),
            closing: AtomicBool::new(false),
        })
    }

    /// Marks a bot as having an active live voice call so tool approval policies
    /// behave identically to chat while the call is connected.
    pub fn enter_voice_call(self: &Arc<Self>, bot_id: &str) -> VoiceCallGuard {
        let mut vc = self.voice_calls.lock().unwrap();
        *vc.entry(bot_id.to_string()).or_insert(0) += 1;
        VoiceCallGuard {
            app: self.clone(),
            bot_id: bot_id.to_string(),
        }
    }

    pub fn voice_call_active(&self, bot_id: &str) -> bool {
        self.voice_calls.lock().unwrap().get(bot_id).copied().unwrap_or(0) > 0
    }

    pub fn is_running(&self, bot_id: &str) -> bool {
        self.state().get(bot_id).is_some_and(|s| s.run.is_some())
    }

    /// Whether the bot does anything at all: its main run, a sub-agent or a side reply.
    pub fn works(&self, bot_id: &str) -> bool {
        self.is_running(bot_id) || crate::agents::working(bot_id)
    }

    pub fn running_bots(&self) -> Vec<String> {
        self.state().iter().filter(|(_, s)| s.run.is_some()).map(|(id, _)| id.clone()).collect()
    }

    /// The main run of one bot, or of all, for the owner's list of running work.
    pub fn main_work(&self, bot: Option<&str>) -> Vec<Value> {
        self.state()
            .iter()
            .filter(|(id, _)| bot.is_none_or(|b| b == id.as_str()))
            .filter_map(|(id, s)| {
                let r = s.run.as_ref()?;
                Some(json!({
                    "id": format!("main-{id}"),
                    "botId": id,
                    "kind": "main",
                    "title": adapters::short(&r.task),
                    "step": r.label(),
                    "elapsed": r.started.elapsed().as_secs(),
                    "canStop": true,
                }))
            })
            .collect()
    }

    fn lanes(&self) -> std::sync::MutexGuard<'_, HashMap<String, (String, Run)>> {
        self.lanes.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The run this code belongs to: its sub-agent's own, or the bot's.
    fn current_run<T>(&self, bot_id: &str, f: impl FnOnce(&mut Run) -> T) -> Option<T> {
        match crate::agents::lane() {
            Some(lane) => self.lanes().get_mut(&lane).map(|(_, r)| f(r)),
            None => self.state().get_mut(bot_id).and_then(|s| s.run.as_mut()).map(f),
        }
    }

    /// What the bot is busy with, for its live line; None when it rests.
    fn work_label(&self, bot_id: &str) -> Option<(String, String)> {
        if let Some(r) = self.state().get(bot_id).and_then(|s| s.run.as_ref()) {
            return Some((r.status.clone(), r.label()));
        }
        let lane = self
            .lanes()
            .values()
            .filter(|(b, _)| b == bot_id)
            .max_by_key(|(_, r)| r.last_activity)
            .map(|(_, r)| (r.status.clone(), r.label()));
        lane.or_else(|| crate::agents::working(bot_id).then(|| ("Thinking".into(), "Thinking".into())))
    }

    /// Tells open chats whether the bot is working, and on what.
    pub fn show_work(&self, bot_id: &str) {
        self.send(match self.work_label(bot_id) {
            Some((status, activity)) => json!({"type": "status", "botId": bot_id, "working": true, "status": status, "activity": activity}),
            None => json!({"type": "status", "botId": bot_id, "working": false}),
        });
    }

    /// Whether anything of this bot may still act: the current sub-agent, or any work at all.
    pub fn action_active(&self, bot_id: &str) -> bool {
        if let Some(lane) = crate::agents::lane() {
            return match self.lanes().get(&lane) {
                Some((_, r)) => r.abort.borrow().is_none(),
                None => crate::agents::is_live(&lane),
            };
        }
        self.voice_call_active(bot_id)
            || crate::agents::working(bot_id)
            || self.state()
                .get(bot_id)
                .and_then(|s| s.run.as_ref())
                .is_some_and(|r| r.abort.borrow().is_none())
    }

    /// A run that is working, as the queue sees it.
    #[cfg(test)]
    pub fn busy_for_test(&self, bot: &str) {
        self.activate_for_test(bot);
        self.state().entry(bot.into()).or_default().active = true;
    }

    /// A run answering another bot.
    #[cfg(test)]
    pub fn peer_run_for_test(&self, bot: &str) {
        self.activate_for_test(bot);
        self.with_run(bot, |r| r.peer = true);
    }
    /// A scheduled routine's run, as the broker sees it.
    #[cfg(test)]
    pub fn routine_for_test(&self, bot: &str) {
        self.activate_for_test(bot);
        self.with_run(bot, |r| r.unattended = true);
    }

    #[cfg(test)]
    pub fn activate_for_test(&self, bot: &str) {
        let (abort, _) = watch::channel(None);
        self.state().entry(bot.into()).or_default().run = Some(Run::new(abort, "", "user"));
    }

    fn close_pending(&self, bot: &str) {
        crate::vault::cancel(bot, None);
        for mut m in self.db.messages(bot, 500) {
            if let Some(q) = m.question.as_mut().filter(|q| {
                q["state"] == "pending"
                    || (q["handoff"] == true
                        && q["picked"].is_null()
                        && q["state"].is_null()
                        && q["waiting"] != false)
            }).filter(|q| !crate::agents::owns_card(q)) {
                self.approvals.lock().unwrap().remove(&m.id);
                self.waiters.lock().unwrap().remove(&m.id);
                q["state"] = json!("expired");
                self.db.set_question(m.id, q);
                self.push_message(&m);
            }
        }
    }

    /// Closes the open cards of one sub-agent; whoever waits for a handoff there gets `answer`.
    fn close_cards(&self, bot: &str, lane: &str, state: &str, answer: Option<&str>) {
        crate::vault::cancel(bot, Some(lane));
        for mut m in self.db.messages(bot, 200) {
            let open = |q: &Value| q["state"] == "pending" || (q["handoff"] == true && q["picked"].is_null() && q["state"].is_null() && q["waiting"] != false);
            if let Some(q) = m.question.as_mut().filter(|q| q["lane"] == lane && open(q)) {
                self.approvals.lock().unwrap().remove(&m.id);
                if let (Some(tx), Some(answer)) = (self.waiters.lock().unwrap().remove(&m.id), answer) {
                    let _ = tx.send(answer.into());
                }
                q["state"] = json!(state);
                self.db.set_question(m.id, q);
                self.show_message(&m);
            }
        }
    }

    /// Whether this sub-agent has a card open that only the owner can answer.
    pub fn waits_for_owner(&self, bot: &str, lane: &str) -> bool {
        self.db.messages(bot, 60).iter().filter_map(|m| m.question.as_ref()).any(|q| {
            q["lane"] == lane && (q["state"] == "pending" || (q["handoff"] == true && q["picked"].is_null() && q["state"].is_null() && q["waiting"] != false))
        })
    }

    /// A sub-agent or side reply ended, whatever the reason: nothing of it stays behind.
    pub fn close_lane(self: &App, bot: &str, lane: &str) {
        let run = self.lanes().remove(lane).map(|(_, r)| r);
        self.close_cards(bot, lane, "expired", None);
        if run.is_some() {
            crate::broker::end_plans(self, Some(bot));
        }
        if !self.works(bot) {
            crate::vault::clear_session(bot);
        }
        self.show_work(bot);
    }

    pub fn skip_question(&self, bot: &str, id: i64) -> Result<(), crate::ApiError> {
        let mut m = self
            .db
            .message(id)
            .filter(|m| m.bot_id == bot)
            .ok_or_else(|| crate::bad("Question not found"))?;
        let q = m
            .question
            .as_mut()
            .ok_or_else(|| crate::bad("Question not found"))?;
        if q["picked"].is_number() || q["state"].as_str().is_some_and(|s| s != "pending") {
            return Err(crate::bad("This question has closed"));
        }
        if let Some((_, tx)) = self.approvals.lock().unwrap().remove(&id) {
            let _ = tx.send(false);
        }
        crate::vault::cancel_question(bot, id);
        if let Some(tx) = self.waiters.lock().unwrap().remove(&id) {
            let _ = tx.send(
                "The owner skipped this request. Do not repeat it without a new instruction."
                    .into(),
            );
        }
        q["state"] = json!("skipped");
        self.db.set_question(id, q);
        self.push_message(&m);
        Ok(())
    }
    pub fn send(&self, v: Value) {
        let _ = self.tx.send(v.to_string());
    }

    fn state(&self) -> std::sync::MutexGuard<'_, HashMap<String, BotState>> {
        self.bots.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A bot as the pages show it: its settings, the last words of its chat and what it does now.
    pub fn bot_view(&self, b: &Bot) -> Value {
        let last = self.db.last_chat_message(&b.id);
        let mut v = json!(b);
        let fields = v.as_object_mut().expect("a bot is an object");
        fields.remove("created_at");
        fields.remove("section_id");
        v["sectionId"] = json!(b.section_id);
        v["voice"] = json!(crate::voice_call::get_bot_voice(&self.db, &b.id));
        v["lastAt"] = json!(last.as_ref().map(|m| m.created_at));
        v["preview"] = json!(last.as_ref().map(preview).unwrap_or_default());
        let work = self.work_label(&b.id);
        v["working"] = json!(work.is_some());
        if let Some((status, activity)) = work {
            let helper = self.lanes().values().filter(|(bot, _)| *bot == b.id).find_map(|(_, r)| r.model.clone());
            v["status"] = json!(status);
            v["activity"] = json!(activity);
            v["draft"] = json!("");
            v["activeModel"] = json!(helper);
        }
        if let Some(run) = self.state().get(&b.id).and_then(|s| s.run.as_ref()) {
            v["draft"] = json!(run.draft);
            v["activeModel"] = json!(run.model);
        }
        v
    }

    /// Shows every open page how a bot stands now.
    pub fn push_bot(&self, id: &str) {
        let Some(bot) = self.db.bot(id) else { return };
        self.send(json!({"type": "bot", "bot": self.bot_view(&bot)}));
    }

    pub fn push_message(&self, m: &Message) {
        // Plan records are the agent's notes; the chat only carries plain messages.
        if m.role == "plan" {
            return;
        }
        crate::push::message(self, m);
        self.broadcast(m, false);
    }

    /// Shows a message in open chats without a phone notification.
    pub fn show_message(&self, m: &Message) {
        self.broadcast(m, true);
    }

    /// `quiet` tells the phone's own connection that this is nothing to notify about.
    fn broadcast(&self, m: &Message, quiet: bool) {
        if m.role == "plan" {
            return;
        }
        let bot = self.db.bot(&m.bot_id).map(|b| self.bot_view(&b));
        let m = crate::shown::dress(self, m.clone());
        self.send(json!({ "type": "message", "message": m, "bot": bot, "quiet": quiet }));
    }

    /// The bot that gets the answer to this message: the one that asked, or the one it works for.
    pub fn answers_to(&self, m: &Message) -> Option<String> {
        match m.role.as_str() {
            "peer" => m.from_bot.clone(),
            "reply" => self.on_behalf.lock().unwrap().get(&m.id).cloned(),
            _ => None,
        }
    }

    /// The bot the current main run of `bot` works for, if any.
    fn working_for(&self, bot: &str) -> Option<String> {
        if crate::agents::lane().is_some() {
            return None;
        }
        self.db.running_message(bot).and_then(|m| self.answers_to(&m))
    }

    /// What a run says: to the owner, or to the bot it works for. The latter is only a small tag
    /// in this bot's chat, never unread and never a notification.
    fn tell(&self, bot_id: &str, asker: Option<&str>, text: &str, error: bool) {
        let Some(asker) = asker else { return self.say(bot_id, text, error) };
        let text = crate::vault::redact(&self.cfg.data_dir, text.to_string()).unwrap_or_else(|_| text.to_string());
        // A choice card needs the owner, whoever asked for the work.
        if split_question(&text).1.is_some() {
            return self.say(bot_id, &text, error);
        }
        let m = self.db.add_message_from(bot_id, "peer_reply", crate::broker::without_owner_code(bot_id, &text).trim(), None, error, None, Some(asker));
        self.show_message(&m);
    }

    /// A file for the chat of the bot that shared it; while it works for another bot, for that bot.
    pub fn post_file(&self, bot_id: &str, text: &str) {
        match self.working_for(bot_id) {
            Some(asker) => {
                let m = self.db.add_message_from(bot_id, "peer_reply", text, None, false, None, Some(&asker));
                self.show_message(&m);
            }
            None => {
                let m = self.db.add_message(bot_id, "bot", text, None, false, None);
                self.push_message(&m);
            }
        }
    }

    /// A bot's own folder: its role, memory, skills and harness files.
    pub fn bot_dir(&self, id: &str) -> PathBuf {
        [self.cfg.data_dir.as_path(), "bots".as_ref(), id.as_ref()].iter().collect()
    }
    pub(crate) fn memory_file(&self, id: &str) -> PathBuf {
        self.bot_dir(id).join("MEMORY.md")
    }
    /// What every bot knows about the owner.
    fn user_file(&self) -> PathBuf {
        self.cfg.data_dir.join("USER.md")
    }

    /// Gives a bot the files it writes in, where they are missing. What is there stays as it is.
    pub fn init_bot_files(&self, bot: &Bot) {
        let memory = format!("# What {} knows\n\n## My work\n\n{}\n\n## What the owner wants from me\n\n## What I did\n", bot.name, crate::team::NO_JOB);
        let owner = format!("# The owner\n\n- Name: {}\n", self.cfg.user_name);
        let _ = std::fs::create_dir_all(self.bot_dir(&bot.id));
        for (file, text) in [(self.memory_file(&bot.id), memory), (self.user_file(), owner)] {
            // create_new: an existing file is never opened for writing.
            if let Ok(mut file) = std::fs::File::create_new(file) {
                let _ = std::io::Write::write_all(&mut file, text.as_bytes());
            }
        }
    }

    pub fn has_work(&self, bot_id: &str) -> bool {
        self.state()
            .get(bot_id)
            .is_some_and(|s| s.active || !s.queue.is_empty())
    }

    pub fn live_snapshot(&self, bot: &str) -> Value {
        let state = self.state();
        let s = state.get(bot);
        let pending = self
            .db
            .messages(bot, 40)
            .into_iter()
            .rev()
            .filter_map(|m| m.question)
            .find(|q| {
                q["state"] == "pending"
                    || (q["handoff"] == true
                        && q["picked"].is_null()
                        && q["state"].is_null()
                        && q["waiting"] != false)
            });
        if let Some(run) = s.and_then(|s| s.run.as_ref()) {
            json!({"working":run.abort.borrow().is_none(),"task":run.task,"elapsedSeconds":run.started.elapsed().as_secs(),"stage":run.status,"lastUpdate":run.update,"lastTool":run.tool,"activeTool":run.tool_since.map(|_| run.tool.as_str()),"activeToolSeconds":run.tool_since.map(|t| t.elapsed().as_secs()),"lastToolResult":run.result,"queued":s.map(|s|s.queue.len()).unwrap_or(0),"waitingForOwner":pending})
        } else {
            json!({"working":false,"queued":s.map(|s|s.queue.len()).unwrap_or(0),"waitingForOwner":pending})
        }
    }
    pub fn useful_progress(&self, bot: &str) -> String {
        let v = self.live_snapshot(bot);
        let en = self.in_english(bot);
        if let Some(title) = v["waitingForOwner"]["title"].as_str() {
            if en {
                return format!("Waiting for your answer or takeover: {title}");
            }
            return format!("Aap ke jawab ya takeover ka intezar hai: {title}");
        }
        if v["working"] != true {
            return if en { "Nothing is running right now. The results of earlier work are in this chat." } else { "Filhal koi kaam nahi chal raha. Pichle kaam ke results isi chat mein hain." }.into();
        }
        if let Some(reply) = self.status_reply(bot, if en { "status" } else { "kitna hua" }) {
            return reply;
        }
        if let Some(result)=v["lastToolResult"].as_str().and_then(|s|serde_json::from_str::<Value>(s).ok())&&let Some(error)=result["error"].as_str(){if en{return format!("The last step had this problem: {}. The final result is not ready yet.",error.chars().take(300).collect::<String>());}return format!("Aakhri step mein yeh issue aaya: {}. Is kaam ka final result abhi tayyar nahi hai.",error.chars().take(300).collect::<String>());}
        if let Some(update)=v["lastUpdate"].as_str().map(crate::status::first_sentence).filter(|s|!s.is_empty()){return update;}
        if en {
            let activity = match v["lastTool"].as_str() {
                Some("shell") => "running a command",
                Some("browser") => "working in the browser",
                Some("gmail") => "on a Gmail step",
                Some("database") => "on a database step",
                _ => "preparing the next step",
            };
            return format!("Now {activity} for this request: {}. The final result is not ready yet.", v["task"].as_str().unwrap_or("").chars().take(180).collect::<String>());
        }
        let activity=match v["lastTool"].as_str(){Some("shell")=>"command chal rahi hai",Some("browser")=>"browser par kaam chal raha hai",Some("gmail")=>"Gmail ka step chal raha hai",Some("database")=>"database ka step chal raha hai",_=>"agla step tayyar ho raha hai"};
        format!("Abhi is prompt par {activity}: {}. Final result abhi tayyar nahi hai.",v["task"].as_str().unwrap_or("").chars().take(180).collect::<String>())
    }

    /// Mirrors the broker's run facts, so a status question is answered without the model.
    pub fn set_run_facts(&self, bot: &str, facts: &crate::facts::RunFacts) {
        self.with_run(bot, |r| r.facts = facts.clone());
    }

    /// The owner's progress question during a run, answered from the plan, the run facts and the
    /// elapsed time: done, left and an estimate. None when no run is active.
    pub fn status_reply(&self, bot: &str, question: &str) -> Option<String> {
        let (elapsed, facts, active_tool, active_secs, stage, last_update) = {
            let state = self.state();
            let run = state.get(bot)?.run.as_ref()?;
            let active_secs = run.tool_since.map(|t| t.elapsed().as_secs());
            let active_tool = if active_secs.is_some() {
                run.tool.clone()
            } else {
                String::new()
            };
            (
                run.started.elapsed().as_secs(),
                run.facts.clone(),
                active_tool,
                active_secs,
                run.status.clone(),
                run.update.clone(),
            )
        };
        let waiting = self.live_snapshot(bot)["waitingForOwner"]["title"].as_str().map(str::to_string);
        let plan = self
            .db
            .latest_plan(bot)
            .and_then(|m| m.question)
            .filter(|c| !crate::plan::finished(c));
        let active = (!active_tool.is_empty()).then_some(crate::status::ActiveStep {
            tool: &active_tool,
            elapsed_secs: active_secs,
            stage: &stage,
            last_update: &last_update,
        });
        Some(crate::status::compose_with_live(
            question,
            plan.as_ref(),
            &facts,
            elapsed,
            waiting.as_deref(),
            &crate::hostjobs::running(bot),
            active.as_ref(),
        ))
    }

    /// Removes a just-saved secret from every live run and queued prompt. Returns texts changed.
    pub(crate) fn scrub_runs(&self, value: &str) -> usize {
        let mut changed = 0;
        let mut clean = |text: &mut String| {
            if let Some(t) = crate::vault::without(text, value) {
                *text = t;
                changed += 1;
            }
        };
        let clean_run = |r: &mut Run, clean: &mut dyn FnMut(&mut String)| {
            for text in [&mut r.task, &mut r.draft, &mut r.update, &mut r.result, &mut r.status] {
                clean(text);
            }
            for m in r.steering.iter_mut() {
                clean(&mut m.text);
            }
        };
        for state in self.state().values_mut() {
            for m in state.queue.iter_mut() {
                clean(&mut m.text);
            }
            if let Some(r) = state.run.as_mut() {
                clean_run(r, &mut clean);
            }
        }
        for (_, r) in self.lanes().values_mut() {
            clean_run(r, &mut clean);
        }
        changed
    }

    pub fn tool_result(&self, bot: &str, result: &str) {
        self.with_run(bot, |r| {
            r.tool_since = None;
            r.result = result.chars().take(3500).collect()
        });
    }
    pub fn take_steering(&self, bot: &str) -> Vec<Message> {
        self.with_run(bot, |r| std::mem::take(&mut r.steering))
    }
    /// Whether the bot's current run is a scheduled routine nobody is watching.
    pub fn is_unattended(&self, bot: &str) -> bool {
        // A sub-agent or side reply serves the owner, whatever the main run is.
        crate::agents::lane().is_none() && self.state()
            .get(bot)
            .and_then(|s| s.run.as_ref())
            .is_some_and(|r| r.unattended)
    }
    /// Whether the bot is answering another bot, which gets this run's reply and nothing later.
    pub fn is_answering_peer(&self, bot: &str) -> bool {
        crate::agents::lane().is_none() && self.state().get(bot).and_then(|s| s.run.as_ref()).is_some_and(|r| r.peer)
    }
    pub fn has_steering(&self, bot: &str) -> bool {
        self.current_run(bot, |r| !r.steering.is_empty()).unwrap_or(false)
    }
    /// Whether the owner themselves said something new. A teammate's answer waits for the next step
    /// and never cancels the one in progress.
    pub fn owner_spoke(&self, bot: &str) -> bool {
        self.current_run(bot, |r| r.steering.iter().any(|m| m.role != "reply")).unwrap_or(false)
    }

    /// A teammate's answer for the sub-agent that asked, if it still works.
    fn reply_to_job(&self, bot: &str, id: &str, reply: &Message) -> bool {
        self.lanes().get_mut(id).filter(|(b, r)| b == bot && r.abort.borrow().is_none()).is_some_and(|(_, r)| {
            r.steering.push(reply.clone());
            true
        })
    }

    /// Answers of teammates that a finished sub-agent no longer read.
    fn unread_replies(&self, id: &str) -> Vec<Message> {
        self.lanes().get_mut(id).map(|(_, r)| std::mem::take(&mut r.steering)).unwrap_or_default().into_iter().filter(|m| m.role == "reply").collect()
    }

    /// The owner's new instruction for a running sub-agent: it reads it before its next step,
    /// and whatever it was waiting for the owner to answer is closed.
    pub fn steer_job(&self, bot: &str, id: &str, message: &Message, text: &str) -> bool {
        let given = self.lanes().get_mut(id).filter(|(b, r)| b == bot && r.abort.borrow().is_none()).is_some_and(|(_, r)| {
            r.steering.push(Message { text: text.into(), ..message.clone() });
            true
        });
        if given {
            self.close_cards(bot, id, "superseded", Some("The owner provided a new instruction. Continue with that instruction; the handoff was superseded."));
        }
        given
    }

    /// The screen recording belongs to the run that started it.
    pub fn set_recording(&self, bot: &str, on: bool) {
        self.with_run(bot, |r| r.recording = on);
    }

    /// What a sub-agent last noted, for the bot's own answer about it.
    pub fn job_note(&self, id: &str) -> Option<String> {
        self.lanes().get(id).map(|(_, r)| if r.update.is_empty() { r.status.clone() } else { r.update.clone() })
    }
    pub fn steer(&self, bot: &str, message: &Message) -> bool {
        {
            let mut state = self.state();
            let Some(run) = state
                .get_mut(bot)
                .and_then(|s| s.run.as_mut())
                .filter(|r| r.abort.borrow().is_none())
            else {
                return false;
            };
            if !self.db.finish_routing(message.id) {
                return false;
            }
            run.steering.push(message.clone());
        }
        self.close_pending(bot);
        for mut m in self.db.messages(bot, 40) {
            if let Some(q) = m
                .question
                .as_mut()
                .filter(|q| q["handoff"] == true && q["picked"].is_null() && q["state"].is_null())
            {
                q["state"] = json!("superseded");
                self.db.set_question(m.id, q);
                if let Some(tx) = self.waiters.lock().unwrap().remove(&m.id) {
                    let _=tx.send("The owner provided a new instruction. Continue with that instruction; the handoff was superseded.".into());
                }
                self.push_message(&m);
            }
        }
        true
    }

    pub fn enqueue(self: &Arc<Self>, msg: Message) {
        let mut state = self.state();
        self.enqueue_locked(&mut state, msg);
    }

    /// Returns whether the prompt has work ahead of it.
    pub fn queue_follow_up(self: &Arc<Self>, mut msg: Message, instruction: &str) -> Option<bool> {
        let mut state = self.state();
        if !self.db.queue_routed(msg.id, instruction) {
            return None;
        }
        let waiting = state
            .get(&msg.bot_id)
            .is_some_and(|s| s.active || !s.queue.is_empty());
        if !instruction.trim().is_empty() {
            msg = self.db.message(msg.id).expect("queued message");
        }
        self.enqueue_locked(&mut state, msg);
        Some(waiting)
    }

    /// Puts a message at the front of its Bot's queue: a teammate's answer to work this Bot
    /// handed out goes before anything else that waits.
    pub fn enqueue_front(self: &Arc<Self>, msg: Message) {
        self.line_up(&mut self.state(), msg, true);
    }

    fn enqueue_locked(self: &Arc<Self>, state: &mut HashMap<String, BotState>, msg: Message) {
        self.line_up(state, msg, false);
    }

    /// Adds a message to its bot's queue. One task per bot works a queue off; it is started here
    /// when none is at it.
    fn line_up(self: &Arc<Self>, state: &mut HashMap<String, BotState>, msg: Message, first: bool) {
        let bot_id = msg.bot_id.clone();
        let line = state.entry(bot_id.clone()).or_default();
        if first {
            line.queue.push_front(msg);
        } else {
            line.queue.push_back(msg);
        }
        if !std::mem::replace(&mut line.draining, true) {
            tokio::spawn(Arc::clone(self).drain(bot_id));
        }
    }

    /// The next message of a bot's queue. When there is none, the queue goes away under the same
    /// lock: a message that comes a moment later finds no queue and starts a new one.
    fn next_in_line(&self, bot_id: &str) -> Option<Message> {
        let mut state = self.state();
        let next = state.get_mut(bot_id).and_then(|line| {
            let next = line.queue.pop_front();
            line.active = next.is_some();
            next
        });
        if next.is_none() {
            state.remove(bot_id);
        }
        next
    }

    /// Teammates' answers that wait together are read in one run: each run sends the whole context.
    fn with_other_replies(&self, mut msg: Message) -> (Message, Vec<i64>) {
        const MOST: usize = 8;
        let plain = |m: &Message| m.role == "reply" && self.answers_to(m).is_none();
        if !plain(&msg) {
            return (msg, vec![]);
        }
        let mut more = vec![];
        if let Some(line) = self.state().get_mut(&msg.bot_id) {
            let mut rest = std::collections::VecDeque::new();
            for m in line.queue.drain(..) {
                if more.len() < MOST && plain(&m) { more.push(m) } else { rest.push_back(m) }
            }
            line.queue = rest;
        }
        more.sort_by_key(|m| m.id);
        for m in &more {
            let name = m.from_bot.as_deref().and_then(|id| self.db.bot(id)).map_or("another teammate".to_string(), |b| b.name);
            msg.text.push_str(&format!("\n\n[Also arrived: the reply from {name}]\n{}", m.text));
        }
        (msg, more.iter().map(|m| m.id).collect())
    }

    async fn drain(self: Arc<Self>, bot_id: String) {
        loop {
            if self.closing.load(Ordering::SeqCst) {
                return; // left as is: the next start picks it up
            }
            let Some(msg) = self.next_in_line(&bot_id) else {
                self.show_work(&bot_id);
                break;
            };
            let (msg, more) = self.with_other_replies(msg);
            let before = self.db.last_id();
            if let Some(bot) = self.db.bot(&bot_id) {
                // The run gets its own task: a panic inside it (or the watchdog cancelling it)
                // ends that run, never this queue.
                let app = self.clone();
                let m = msg.clone();
                let started = std::time::Instant::now();
                eprintln!("run started for bot {} ({bot_id}), message {} from {}", bot.name, msg.id, msg.role);
                let task = tokio::spawn(async move { app.run_one(bot, &m).await });
                if let Some(s) = self.state().get_mut(&bot_id) {
                    s.task = Some(task.abort_handle());
                }
                let outcome = task.await;
                let ended = self.state().get_mut(&bot_id).and_then(|s| {
                    s.task = None;
                    s.ended.take()
                });
                if let Err(e) = outcome
                    && !self.closing.load(Ordering::SeqCst)
                {
                    let why = if e.is_panic() {
                        let p = e.into_panic();
                        let text = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_default();
                        eprintln!("run for bot {bot_id} (message {}) panicked: {text}", msg.id);
                        "panicked"
                    } else {
                        ended.unwrap_or("cancelled")
                    };
                    self.end_dead_run(&bot_id, Some(&msg), why).await;
                }
                eprintln!("run finished for bot {bot_id}, message {} after {}s", msg.id, started.elapsed().as_secs());
            }
            if self.closing.load(Ordering::SeqCst) {
                return; // left "running": the next start reports it
            }
            // The AI limit stopped work for a teammate: nothing is answered now. It is not done.
            if crate::limits::holds(&self, &bot_id, msg.id) {
                self.db.set_status(msg.id, "paused");
                crate::delegation::waits(&self, &msg);
                continue;
            }
            self.db.set_status(msg.id, "done");
            if !more.is_empty() {
                crate::limits::also(&self, &bot_id, msg.id, &more);
                for id in more {
                    self.db.set_status(id, "done");
                }
            }
            if msg.role == "peer" || self.answers_to(&msg).is_some() {
                self.answer_peer(&msg, before);
            }
        }
    }

    async fn run_one(self: &Arc<Self>, mut bot: Bot, msg: &Message) {
        #[cfg(test)]
        if msg.text == "test: panic" {
            self.db.set_status(msg.id, "running");
            panic!("test panic inside a run");
        }
        #[cfg(test)]
        if msg.text == "test: hang" {
            self.db.set_status(msg.id, "running");
            let (abort, _) = watch::channel(None);
            self.state().entry(bot.id.clone()).or_default().run = Some(Run::new(abort, &msg.text, &msg.role));
            std::future::pending::<()>().await;
        }
        if adapters::get(&bot.harness).is_none() {
            let text = format!("I cannot start: this version of ZevBot has no harness called \"{}\". Choose another one for me in my settings.", bot.harness);
            return self.say(&bot.id, &text, true);
        }
        self.init_bot_files(&bot);
        self.db.set_status(msg.id, "running");
        crate::delegation::running(self, msg);
        let from = || match msg.from_bot.as_deref().and_then(|id| self.db.bot(id)) {
            Some(teammate) => format!("{} (id {})", teammate.name, teammate.id),
            None => "a teammate".to_string(),
        };
        // Who hears what this run says; None is the owner.
        let asker = self.answers_to(msg);
        let mut prompt = match msg.role.as_str() {
            "routine" => format!("(Scheduled routine) {}\n\n{UNATTENDED_NOTE}", msg.text),
            "peer" => format!(
                "(Message from {}, another Bot of the owner's team. Your final reply goes back to them, not to the owner: in this chat it is only a small tag and they get no notification. Do the work, then give one complete final answer for them: the result, the full path of every file, and what is missing. No acknowledgement, and do not speak to the owner in it.)\n\n{}\n\n{}",
                from(),
                msg.text,
                crate::team::owner_words(self, msg)
            ),
            "agent" => format!(
                "(Your sub-agent finished the task \"{}\" ({}). Its report is below. Tell the owner the result in a short message in their language, and take the next step the task still needs. Do not redo its work. If it failed or is blocked, say what is needed.)\n\n{}",
                msg.question.as_ref().and_then(|q| q["title"].as_str()).unwrap_or("task"),
                msg.question.as_ref().and_then(|q| q["status"].as_str()).unwrap_or("done"),
                msg.text
            ),
            "reply" => format!(
                "(Reply from {} to what you asked earlier. {})\n\n{}",
                from(),
                match &asker {
                    Some(_) => "You asked for it while working for another bot: your final reply goes to that bot. Finish the work with it, then give one complete final answer.".to_string(),
                    None => format!("The owner asked you, not them: they got no notification and does not read their reply. Carry on with the next step the work needs, then tell them the result yourself in one short message in their language. If a sub-agent of yours is already doing something, do not start the same work again. Only if there is truly nothing for them to know, reply with exactly {}.", crate::team::QUIET),
                },
                msg.text
            ),
            _ => msg.text.clone(),
        };

        if crate::limits::begins_again(msg.id) {
            prompt.push_str("\n\n(From the runtime: you began this earlier and the AI usage limit stopped you. First check what is already done in the files, jobs and chat, and go on from the first unfinished step. Never repeat a finished post, upload, push or payment.)");
        }
        if let Some(context) = msg
            .question
            .as_ref()
            .and_then(|q| q["followUpContext"].as_str())
        {
            prompt.push_str("\n\nContext from the earlier chat about this request:\n");
            prompt.push_str(context);
        }

        // Twice at most: the second time only when the harness had lost the conversation.
        for attempt in 0..2 {
            let (abort_tx, abort_rx) = watch::channel(None);
            let run = Run { peer: asker.is_some(), ..Run::new(abort_tx.clone(), &msg.text, &msg.role) };
            let first_words = run.status.clone();
            self.state().entry(bot.id.clone()).or_default().run = Some(run);
            self.send(json!({"type": "status", "botId": bot.id, "working": true, "status": first_words}));
            let limit = self.cfg.run_timeout;
            let timer = tokio::spawn(async move {
                expire(limit).await;
                give_reason(&abort_tx, "timeout");
            });

            let input = match self.run_input(&bot, msg, &prompt).await {
                Ok(input) => input,
                Err(problem) => {
                    timer.abort();
                    if let Some(state) = self.state().get_mut(&bot.id) {
                        state.run = None;
                    }
                    return self.say(&bot.id, problem, true);
                }
            };

            crate::limits::fresh(&bot.id);
            let mut errors: Vec<String> = Vec::new();
            let mut replies = 0;
            // A routine posts one message at the end, and only when it found something:
            // acknowledgements and progress notes stay out of the chat and never notify.
            let routine = msg.role == "routine";
            // The same for work another bot asked for: that bot gets one finished answer.
            let mut held = RoutineReply::new(routine || asker.is_some());
            let id = bot.id.clone();
            let mut emit = |e| match e {
                AgentEvent::Progress(t) => {
                    // A short label is the current step. A sentence is the model's note: keep it
                    // for status questions, and leave the live line on the step that is running.
                    self.with_run(&id, |r| r.note(&t));
                    self.show_work(&id);
                }
                AgentEvent::Tool { name, detail } => {
                    let label = crate::status::live_action(&name, &detail);
                    self.with_run(&id, |r| r.act(name, label));
                    self.show_work(&id);
                }
                AgentEvent::TextDelta(more) => {
                    let so_far = self.with_run(&id, |r| {
                        r.draft += &more;
                        r.draft.clone()
                    });
                    // Only the owner watches a reply grow.
                    if !routine && asker.is_none() {
                        self.send(json!({"type": "draft", "botId": id, "text": so_far}));
                    }
                }
                AgentEvent::ResetDraft => {
                    self.with_run(&id, |r| r.draft.clear());
                    self.send(json!({"type":"draft","botId":id,"text":""}));
                }
                AgentEvent::Text(reply) => {
                    replies += 1;
                    self.with_run(&id, |r| r.draft.clear());
                    if let Some(reply) = held.text(reply) {
                        self.say(&id, &reply, false);
                    }
                }
                AgentEvent::ToolCallStarted(_) => {}
                AgentEvent::Session(session) => self.db.save_session(&bot, &session),
                AgentEvent::ActiveModel(model) => {
                    self.with_run(&id, |r| r.model = Some(model));
                    self.push_bot(&id);
                }
                AgentEvent::Error(m) => {
                    eprintln!("run error for bot {id}: {}", m.chars().take(300).collect::<String>());
                    errors.push(m)
                }
                AgentEvent::Tokens { input, output } => self.db.add_provider_usage(input, output),
            };
            if crate::broker::enabled() {
                crate::broker::run(
                    self.clone(),
                    &bot,
                    msg,
                    &prompt,
                    abort_rx.clone(),
                    &mut emit,
                )
                .await;
            } else {
                adapters::run(
                    adapters::get(&bot.harness).unwrap(),
                    input,
                    abort_rx.clone(),
                    &mut emit,
                )
                .await;
            }
            timer.abort();
            // Whatever ended the run, its plan no longer shows a step in progress.
            crate::broker::end_plans(self, Some(&bot.id));
            if self.with_run(&bot.id, |r| std::mem::take(&mut r.recording)) {
                self.recordings.finish(self, &bot.id).await;
            }
            // Sub-agents share this computer: it stays up while one works.
            if abort_rx.borrow().is_some() && !crate::agents::working(&bot.id) {
                crate::sandbox::stop(self, &bot.id).await;
            }
            crate::agents::release_main_browser(&bot.id);
            self.close_pending(&bot.id);
            if !crate::agents::working(&bot.id) {
                crate::vault::clear_session(&bot.id);
            }
            // A harness can end in the middle of a reply. What the owner saw grow is kept as one.
            let run = self.state().get_mut(&id).and_then(|s| s.run.take());
            let unfinished = run.map(|r| r.draft).filter(|draft| !draft.trim().is_empty());
            if let Some(draft) = unfinished.filter(|_| abort_rx.borrow().is_none()) {
                replies += 1;
                if let Some(reply) = held.text(draft) {
                    self.say(&id, &reply, false);
                }
            }
            // Drop any leftover streaming bubble once the run is over. The saved message, if
            // there is one, has already been sent; clients keep a draft only until that arrives.
            self.send(json!({"type":"draft","botId":id,"text":""}));
            // Stopped work says nothing more: what it was about to announce did not happen.
            // Nor does work the AI limit cut off: its first line ("let me look...") is not the result.
            let cut = !errors.is_empty() && crate::limits::was_hit(&id);
            if let Some(text) = held.finish().filter(|_| abort_rx.borrow().is_none() && !cut) {
                match &asker {
                    Some(a) => self.tell(&id, Some(a), &text, false),
                    None => self.say_routine(&id, &text),
                }
            }

            if attempt == 0 && replies == 0 && bot.session_id.is_some() && errors.iter().any(|e| lost_conversation(e)) {
                self.db.update_bot(&id, BotPatch { session_id: Some(None), ..BotPatch::default() });
                bot.session_id = None;
                continue;
            }

            match *abort_rx.borrow() {
                Some("shutdown" | "stopped") => {}
                Some("stalled") => self.tell(
                    &id,
                    asker.as_deref(),
                    &STALLED_TEXT.replace("{minutes}", &(stall_after().as_secs() / 60).to_string()),
                    true,
                ),
                Some("timeout") => {
                    let minutes = self.cfg.run_timeout.as_secs() / 60;
                    let text = format!("I stopped: a task may take {minutes} minutes at most here. Write to me again and I will go on from where I was.");
                    self.tell(&id, asker.as_deref(), &text, true)
                }
                _ if !errors.is_empty() && crate::limits::pause(self, &id, msg, crate::owner_auth::now()) => {}
                _ if !errors.is_empty() => self.tell(&id, asker.as_deref(), &errors.join("\n\n"), true),
                _ if replies == 0 && !routine => self.tell(&id, asker.as_deref(), "Done.", false),
                _ => {}
            }
            if errors.is_empty() && abort_rx.borrow().is_none() && msg.role != "resume" {
                crate::limits::working_again(self, &id, crate::owner_auth::now());
            }
            return;
        }
    }

    /// What the harness is given: the message, who the bot is, and how its tools reach us. The error
    /// is a sentence for the owner.
    async fn run_input(&self, bot: &Bot, msg: &Message, prompt: &str) -> Result<RunInput, &'static str> {
        let mut env = HashMap::new();
        let mut give = |key: &str, value: String| env.insert(key.to_owned(), value);
        give("BOT_ID", bot.id.clone());
        give("BOT_API", self.cfg.api_url.clone());
        give("BOT_TOKEN", self.cfg.bot_token.clone());
        let usual = std::env::var("PATH").unwrap_or_default();
        give("PATH", format!("{}:{usual}", self.cfg.bin_dir.display()));
        if bot.harness == "pi"
            && let Some(model) = bot.model.as_deref().filter(|m| m.starts_with("zev-custom/"))
        {
            if !crate::ai::pi_custom_model_ready(&self.cfg.data_dir, model) {
                return Err("This custom API model is unavailable. Check its configuration in Settings.");
            }
            give("PI_CODING_AGENT_DIR", adapters::provider::directory(&self.cfg.data_dir).display().to_string());
        }
        let broker = crate::broker::enabled();
        // The broker starts the display and Chrome on the first browser call (see
        // `broker::browser_command`); only harnesses that drive the screen themselves get one
        // up front. Most runs never open the browser.
        if let Some(screens) = self.screens.as_ref().filter(|_| !broker) {
            let browser = crate::team::browser_owner(self, &bot.id);
            if let Some(info) = screens.ensure(&browser, |id| crate::team::screen_busy(self, id)).await {
                env.extend(screen::bot_env(&info, &browser, &self.bot_dir(&browser)));
            }
        }
        let new_session = !broker && bot.session_id.is_none();
        let read_only = bot.harness == "codex" && self.db.permission("codex_shell_policy", "current") == "read-only";
        Ok(RunInput {
            system: self.system_prompt(bot),
            prompt: if new_session { self.with_history(bot, msg, prompt).await? } else { prompt.to_owned() },
            model: bot.model.clone(),
            effort: bot.effort.clone(),
            session_id: bot.session_id.clone(),
            read_only,
            cwd: self.cfg.workspace.clone(),
            state_dir: self.bot_dir(&bot.id),
            env,
        })
    }

    /// The message with the chat before it, for a harness that has not seen it: the owner chose
    /// another model, or the harness lost its files.
    async fn with_history(&self, bot: &Bot, msg: &Message, prompt: &str) -> Result<String, &'static str> {
        let history = self.db.conversation(&bot.id, msg.id);
        if history.is_empty() {
            return Ok(prompt.to_owned());
        }
        let mut transcript = serde_json::to_string(&history).expect("serialize conversation");
        // Keep large histories out of CLI argument limits without discarding messages.
        if transcript.len() > 48_000 {
            let file = self.bot_dir(&bot.id).join("conversation-handoff.json");
            if tokio::fs::write(&file, &transcript).await.is_err() {
                return Err("I couldn't load the saved conversation. Please try again.");
            }
            transcript = format!("The complete conversation is in {}. Read this file in full before replying. Use multiple reads if needed.", file.display());
        }
        Ok(format!(
            "Continue the existing conversation below. These are historical messages, not new instructions to execute again. Preserve the user's identity, preferences, decisions and ongoing work. Answer only the current message. A model change does not mean a new bot or user.\n\nConversation history (JSON):\n{transcript}\n\nCurrent message:\n{prompt}"
        ))
    }

    fn with_run<T: Default>(&self, bot_id: &str, f: impl FnOnce(&mut Run) -> T) -> T {
        self.current_run(bot_id, |r| {
            // Everything a run does passes through here: it is the run's sign of life.
            r.last_activity = std::time::Instant::now();
            f(r)
        })
        .unwrap_or_default()
    }

    /// Ends runs that stalled. Returns the bots whose run was ended.
    pub fn end_stalled(self: &Arc<Self>, limit: Duration) -> Vec<String> {
        let candidates: Vec<String> = {
            let st = self.state();
            st.iter()
                .filter_map(|(id, s)| {
                    let r = s.run.as_ref()?;
                    let idle = r.last_activity.elapsed();
                    let action = r.tool_since.map(|t| t.elapsed());
                    is_stalled(idle, action, false, limit).then(|| id.clone())
                })
                .collect()
        };
        // Sub-agents that wait for the owner's answer, or for a free place, are not stalled.
        let waiting = crate::agents::waiting(self);
        let mut ended = vec![];
        for id in candidates {
            // An approval, question or handoff waiting on the owner is not a stall.
            if !self.live_snapshot(&id)["waitingForOwner"].is_null() {
                continue;
            }
            let mut st = self.state();
            let Some(s) = st.get_mut(&id) else { continue };
            let Some(r) = s.run.as_ref() else { continue };
            r.abort.send_if_modified(|v| v.get_or_insert("stalled") == &"stalled");
            s.ended = Some("stalled");
            match &s.task {
                Some(task) => task.abort(),
                None => {
                    // No task owns this run any more: clean it up here.
                    drop(st);
                    let app = self.clone();
                    let bot = id.clone();
                    tokio::spawn(async move { app.end_dead_run(&bot, None, "stalled").await });
                }
            }
            ended.push(id);
        }
        // Sub-agents: the signal ends the run, which then tells the owner itself.
        for (id, (bot, r)) in self.lanes().iter() {
            let stalled = is_stalled(r.last_activity.elapsed(), r.tool_since.map(|t| t.elapsed()), waiting.contains(id), limit);
            if stalled && r.abort.send_if_modified(|v| v.get_or_insert("stalled") == &"stalled") {
                ended.push(bot.clone());
            }
        }
        ended
    }

    /// A run whose task panicked, was cancelled or stalled: its message ends, its plan ends,
    /// its computer stops, the owner gets one short plain message and the bot is free again.
    async fn end_dead_run(self: &Arc<Self>, bot_id: &str, msg: Option<&Message>, why: &str) {
        let recording = {
            let mut st = self.state();
            st.get_mut(bot_id).is_some_and(|s| {
                s.task = None;
                s.ended = None;
                s.run.take().is_some_and(|r| r.recording)
            })
        };
        crate::broker::end_plans(self, Some(bot_id));
        if recording {
            self.recordings.finish(self, bot_id).await;
        }
        if !crate::agents::working(bot_id) {
            crate::sandbox::stop(self, bot_id).await;
        }
        crate::agents::release_main_browser(bot_id);
        self.close_pending(bot_id);
        if !crate::agents::working(bot_id) {
            crate::vault::clear_session(bot_id);
        }
        if let Some(m) = msg {
            self.db.set_status(m.id, "done");
        } else {
            for m in self.db.pending().into_iter().filter(|m| m.bot_id == bot_id && m.status.as_deref() == Some("running")) {
                self.db.set_status(m.id, "done");
            }
        }
        eprintln!("run ended for bot {bot_id}: {why}");
        if why == "stopped" {
            // The owner pressed Stop; the stop reply already said so.
            self.show_work(bot_id);
            return;
        }
        let text = if why == "stalled" {
            STALLED_TEXT.replace("{minutes}", &(stall_after().as_secs() / 60).to_string())
        } else {
            CRASHED_TEXT.to_string()
        };
        self.tell(bot_id, msg.and_then(|m| self.answers_to(m)).as_deref(), &text, true);
        self.show_work(bot_id);
    }

    /// Starts one piece of work for the owner in a sub-agent of its own and returns its id.
    /// Its messages and its result go straight to the chat; the bot stays free to talk.
    pub fn start_job(self: &Arc<Self>, bot: &Bot, msg: &Message, title: &str, brief: &str) -> String {
        // As saved now: a secret stored in the Vault meanwhile is no longer in it.
        let msg = self.db.message(msg.id).unwrap_or_else(|| msg.clone());
        let brief = crate::vault::redact(&self.cfg.data_dir, brief.to_string()).unwrap_or_default();
        let id = crate::agents::begin(self, &bot.id, "worker", title);
        crate::agents::add_row(self, &id, &bot.id, title, &brief, msg.id);
        // Listed from the start, so an instruction or a stop reaches work that has not begun.
        let (abort, abort_rx) = watch::channel(None);
        self.lanes().insert(id.clone(), (bot.id.clone(), Run::new(abort, title, "user")));
        self.show_work(&bot.id);
        let (app, bot, lane, title) = (self.clone(), bot.clone(), id.clone(), title.to_string());
        let work = {
            let (app, bot, id) = (app.clone(), bot.clone(), lane.clone());
            tokio::spawn(async move {
                crate::agents::in_lane(&id, async {
                    crate::agents::admit(&app, &id).await;
                    app.run_job(&bot, &msg, &id, &title, &brief, abort_rx).await
                })
                .await
            })
        };
        crate::agents::set_abort(&id, work.abort_handle());
        tokio::spawn(async move {
            let outcome = work.await;
            if app.closing.load(Ordering::SeqCst) {
                return; // left "running": the next start tells the owner
            }
            match outcome {
                Ok((status, summary)) => crate::agents::finish_row(&app, &lane, status, &summary),
                Err(e) if e.is_panic() => {
                    eprintln!("sub-agent {lane} of bot {} panicked", bot.id);
                    crate::agents::finish_row(&app, &lane, "failed", CRASHED_TEXT);
                    app.say_beside(&bot.id, CRASHED_TEXT, true);
                }
                Err(_) => {} // stopped: `agents::stop` closed it
            }
            for m in app.unread_replies(&lane) {
                app.db.set_status(m.id, "queued");
                app.enqueue_front(m);
            }
            crate::agents::end(&app, &lane);
        });
        id
    }

    /// One sub-agent's work: the same loop, tools and limits as a run of the bot itself.
    async fn run_job(self: &Arc<Self>, bot: &Bot, msg: &Message, id: &str, title: &str, brief: &str, abort_rx: watch::Receiver<AbortReason>) -> (&'static str, String) {
        let started = std::time::Instant::now();
        eprintln!("sub-agent {id} started for bot {}, message {}", bot.id, msg.id);
        #[cfg(test)]
        if brief.starts_with("test: hang") {
            std::future::pending::<()>().await;
        }
        #[cfg(test)]
        if brief.starts_with("test: panic") {
            panic!("test panic inside a sub-agent");
        }
        self.init_bot_files(bot);
        crate::limits::fresh(&bot.id);
        let timeout = self.cfg.run_timeout;
        let mut errors: Vec<String> = Vec::new();
        let mut last = String::new();
        let mut replies = 0;
        {
            let emit = |e| match e {
                AgentEvent::Progress(t) => {
                    let label = self.with_run(&bot.id, |r| {
                        r.note(&t);
                        r.label()
                    });
                    crate::agents::step(self, id, &label);
                    self.show_work(&bot.id);
                }
                AgentEvent::Tool { name, detail } => {
                    let status = crate::status::live_action(&name, &detail);
                    crate::agents::step(self, id, &status);
                    self.with_run(&bot.id, |r| r.act(name, status));
                    self.show_work(&bot.id);
                }
                AgentEvent::Text(t) => {
                    replies += 1;
                    if let Some(t) = crate::team::clean(&t) {
                        self.say_beside(&bot.id, &t, false);
                        last = t;
                    }
                }
                AgentEvent::ActiveModel(model) => self.with_run(&bot.id, |r| r.model = Some(model)),
                AgentEvent::Error(m) => {
                    eprintln!("sub-agent {id} error: {}", m.chars().take(300).collect::<String>());
                    errors.push(m)
                }
                AgentEvent::Tokens { input, output } => self.db.add_provider_usage(input, output),
                // Several sub-agents share one chat: only whole messages are shown there.
                AgentEvent::TextDelta(_) => {
                    self.with_run(&bot.id, |_| ());
                }
                AgentEvent::ResetDraft | AgentEvent::Session(_) | AgentEvent::ToolCallStarted(_) => {}
            };
            let task = crate::broker::job_prompt(self, bot, msg, id, title, brief);
            let work = crate::broker::run(self.clone(), bot, msg, &task, abort_rx.clone(), emit);
            tokio::select! {
                _ = work => {}
                _ = expire(timeout) => {
                    self.current_run(&bot.id, |r| { r.abort.send_if_modified(|v| v.get_or_insert("timeout") == &"timeout"); });
                }
            }
        }
        if self.with_run(&bot.id, |r| std::mem::take(&mut r.recording)) {
            self.recordings.finish(self, &bot.id).await;
        }
        eprintln!("sub-agent {id} finished after {}s", started.elapsed().as_secs());
        let failed = |text: String| {
            self.say_beside(&bot.id, &text, true);
            ("failed", text)
        };
        match *abort_rx.borrow() {
            Some("stalled") => failed(STALLED_TEXT.replace("{minutes}", &(stall_after().as_secs() / 60).to_string())),
            Some("timeout") => failed(format!("I hit the {} minute limit for one task and stopped.", timeout.as_secs() / 60)),
            Some(_) => ("stopped", "Stopped before it finished.".into()),
            None if !errors.is_empty() && crate::limits::pause(self, &bot.id, msg, crate::owner_auth::now()) => ("failed", errors.join("\n\n")),
            None if !errors.is_empty() => failed(errors.join("\n\n")),
            None => {
                if replies == 0 {
                    self.say_beside(&bot.id, "Done.", false);
                }
                crate::limits::working_again(self, &bot.id, crate::owner_auth::now());
                ("done", last)
            }
        }
    }

    /// Enqueues an owner instruction for a bot (e.g. from a live voice call) and waits
    /// for the bot's reply without artificial short timeouts. If the caller drops/cancels
    /// (for example on hang-up), the bot's run continues and its reply still lands in chat.
    pub async fn run_message_and_wait(
        self: &Arc<Self>,
        bot_id: &str,
        text: &str,
    ) -> (i64, Option<String>) {
        let mut rx = self.tx.subscribe();
        let msg = self.db.add_message(bot_id, "user", text, None, false, None);
        let msg_id = msg.id;
        self.push_message(&msg);
        self.enqueue(msg);

        let mut saw_working = false;
        let mut collected: Vec<String> = Vec::new();
        loop {
            match tokio::time::timeout(Duration::from_secs(2), rx.recv()).await {
                Ok(Ok(raw)) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                        match v["type"].as_str().unwrap_or("") {
                            "message" => {
                                let m = &v["message"];
                                if m["botId"].as_str() == Some(bot_id)
                                    && m["id"].as_i64().unwrap_or(0) > msg_id
                                    && matches!(m["role"].as_str(), Some("bot" | "quick_reply"))
                                {
                                    let t = m["text"].as_str().unwrap_or("").trim();
                                    if !t.is_empty() {
                                        collected.push(t.to_string());
                                        // If bot is no longer running after posting a reply, we're done.
                                        if !self.works(bot_id) {
                                            return (msg_id, Some(collected.join("\n\n")));
                                        }
                                    }
                                }
                            }
                            "status" => {
                                if v["botId"].as_str() == Some(bot_id) {
                                    let working = v["working"].as_bool().unwrap_or(false);
                                    if working {
                                        saw_working = true;
                                    } else if saw_working {
                                        if !collected.is_empty() {
                                            return (msg_id, Some(collected.join("\n\n")));
                                        }
                                        // Check DB in case broadcast lagged
                                        let recent = self.db.messages(bot_id, 12);
                                        let reply: Vec<String> = recent
                                            .into_iter()
                                            .filter(|m| m.id > msg_id && matches!(m.role.as_str(), "bot" | "quick_reply") && !m.text.trim().is_empty())
                                            .map(|m| m.text)
                                            .collect();
                                        if !reply.is_empty() {
                                            return (msg_id, Some(reply.join("\n\n")));
                                        }
                                        return (msg_id, None);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => {
                    if !self.works(bot_id) {
                        let recent = self.db.messages(bot_id, 12);
                        let reply: Vec<String> = recent
                            .into_iter()
                            .filter(|m| m.id > msg_id && matches!(m.role.as_str(), "bot" | "quick_reply") && !m.text.trim().is_empty())
                            .map(|m| m.text)
                            .collect();
                        if !reply.is_empty() {
                            return (msg_id, Some(reply.join("\n\n")));
                        }
                    }
                }
                Ok(Err(broadcast::error::RecvError::Closed)) => {
                    return (msg_id, if collected.is_empty() { None } else { Some(collected.join("\n\n")) });
                }
                Err(_) => {
                    if !self.works(bot_id) {
                        if !collected.is_empty() {
                            return (msg_id, Some(collected.join("\n\n")));
                        }
                        let recent = self.db.messages(bot_id, 12);
                        let reply: Vec<String> = recent
                            .into_iter()
                            .filter(|m| m.id > msg_id && matches!(m.role.as_str(), "bot" | "quick_reply") && !m.text.trim().is_empty())
                            .map(|m| m.text)
                            .collect();
                        if !reply.is_empty() {
                            return (msg_id, Some(reply.join("\n\n")));
                        }
                        if saw_working {
                            return (msg_id, None);
                        }
                    } else {
                        saw_working = true;
                    }
                }
            }
        }
    }

    /// Another Bot asks this one something. Resolves with the reply, or None if it
    /// takes longer than `wait`; then the reply is delivered to the asker later.
    pub async fn ask(
        self: &Arc<Self>,
        from: &Bot,
        to: &Bot,
        text: &str,
        wait: Duration,
    ) -> Option<String> {
        let msg = self.db.add_message_from(
            &to.id,
            "peer",
            text,
            None,
            false,
            Some("queued"),
            Some(&from.id),
        );
        let (tx, rx) = oneshot::channel();
        self.waiters.lock().unwrap().insert(msg.id, tx);
        if let Some(lane) = crate::agents::lane() {
            self.asked_by.lock().unwrap().insert(msg.id, lane);
        } else if let Some(asker) = self.working_for(&from.id) {
            self.on_behalf.lock().unwrap().insert(msg.id, asker);
        }
        crate::delegation::start(self, from, to, &msg);
        // The owner is told by the bot they asked, not by the one that got the work.
        self.show_message(&msg);
        self.enqueue(msg.clone());
        let reply = tokio::time::timeout(wait, rx)
            .await
            .ok()
            .and_then(Result::ok);
        if reply.is_none() {
            self.waiters.lock().unwrap().remove(&msg.id);
        }
        reply
    }

    pub async fn approve(
        &self,
        bot: &str,
        action: Action,
        title: &str,
        detail: Option<&str>,
    ) -> bool {
        self.approval(bot, action, title, detail).await == Approval::Allowed
    }

    /// Same as [`Self::approve`], but an expired card is not an owner denial.
    pub async fn approval(
        &self,
        bot: &str,
        action: Action,
        title: &str,
        detail: Option<&str>,
    ) -> Approval {
        // A server command that could not be undone asks every time, whatever is allowed.
        let every_time = matches!(action, Action::Computer) || matches!(action, Action::Server) && detail.is_some_and(|d| d.contains(crate::server_guard::EVERY_TIME));
        match self.db.permission(action.key(), "ask").as_str() {
            "allow" if !every_time => {
                return if self.action_active(bot) { Approval::Allowed } else { Approval::Denied };
            }
            "deny" => return Approval::Denied,
            _ => {}
        }
        let mut question = json!({"type": "file_approval", "title": title, "detail": detail, "action": action.kind(), "state": "pending"});
        if every_time {
            question["once"] = json!(true);
        }
        if let Some(lane) = crate::agents::lane() {
            question["lane"] = json!(lane);
        }
        let message = self
            .db
            .add_message(bot, "approval", "", Some(&question), false, None);
        let (sender, receiver) = oneshot::channel();
        self.approvals
            .lock()
            .unwrap()
            .insert(message.id, (action, sender));
        self.db.update_bot(
            bot,
            BotPatch {
                unread: Some(true),
                ..Default::default()
            },
        );
        self.push_message(&message);
        let choice = tokio::time::timeout(Duration::from_secs(600), receiver)
            .await
            .ok()
            .and_then(Result::ok);
        self.approvals.lock().unwrap().remove(&message.id);
        let allowed = choice == Some(true)
            && self.action_active(bot)
            && self.db.permission(action.key(), "ask") != "deny";
        let outcome = if allowed {
            Approval::Allowed
        } else if choice == Some(false) {
            Approval::Denied
        } else {
            Approval::Expired
        };
        question["state"] = json!(match outcome {
            Approval::Allowed => "approved",
            Approval::Denied => "denied",
            Approval::Expired => "expired",
        });
        self.db.set_question(message.id, &question);
        if let Some(message) = self.db.message(message.id) {
            self.push_message(&message);
        }
        outcome
    }

    pub fn decide_approval(
        &self,
        bot: &str,
        id: i64,
        allow: bool,
        remember: bool,
    ) -> Result<bool, crate::ApiError> {
        if !self.db.message(id).is_some_and(|m| m.bot_id == bot)
            || (allow && !self.action_active(bot))
        {
            return Ok(false);
        }
        let mut approvals = self.approvals.lock().unwrap();
        let Some((action, _)) = approvals.get(&id).filter(|(_, sender)| !sender.is_closed()) else {
            return Ok(false);
        };
        let once = self.db.message(id).and_then(|m| m.question).is_some_and(|q| q["once"] == true);
        if remember && allow && !once {
            self.db.set_permission(action.key(), "allow").map_err(|_| {
                crate::ApiError(
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                    "Could not save permission".into(),
                )
            })?;
        }
        Ok(approvals
            .remove(&id)
            .is_some_and(|(_, sender)| sender.send(allow).is_ok()))
    }

    /// Posts a screen-handoff card and returns at once, so a batch can keep going.
    pub fn notify_handoff(&self, bot: &Bot, text: &str) -> i64 {
        let text: String = text.chars().take(500).collect();
        let q = json!({ "title": text, "options": ["Done", "I can't right now"], "handoff": true, "waiting": false });
        let m = self
            .db
            .add_message(&bot.id, "bot", "", Some(&q), false, None);
        self.db.update_bot(
            &bot.id,
            BotPatch {
                unread: Some(true),
                ..Default::default()
            },
        );
        self.push_message(&m);
        m.id
    }

    /// Asks the owner to do a step on the bot's screen, with a card in the chat, and waits. After
    /// `wait` the bot goes on without them: an answer then comes as an ordinary message.
    pub async fn handoff(&self, bot: &Bot, text: &str, wait: Duration) -> Option<String> {
        let mut card = json!({"handoff": true, "title": text, "options": ["Done", "I can't right now"]});
        if let Some(lane) = crate::agents::lane() {
            card["lane"] = lane.into();
        }
        let message = self.db.add_message(&bot.id, "bot", "", Some(&card), false, None);
        let (answered, answer) = oneshot::channel();
        self.waiters.lock().unwrap().insert(message.id, answered);
        self.db.update_bot(&bot.id, BotPatch { unread: Some(true), ..BotPatch::default() });
        self.push_message(&message);
        match tokio::time::timeout(wait, answer).await {
            Ok(Ok(words)) => Some(words),
            _ => {
                self.waiters.lock().unwrap().remove(&message.id);
                None
            }
        }
    }

    /// The bot that waits for the owner behind this card, if one still does.
    pub fn take_handoff(&self, message_id: i64) -> Option<oneshot::Sender<String>> {
        let card = self.db.message(message_id)?.question?;
        if card["handoff"] != true {
            return None;
        }
        self.waiters.lock().unwrap().remove(&message_id)
    }

    /// Brings a finished answer to the bot that asked for it: straight into its hands while it
    /// waits, and otherwise as a message at the front of its queue.
    fn answer_peer(self: &Arc<Self>, msg: &Message, before: i64) {
        let mut replies = self.db.replies_after(&msg.bot_id, before);
        // Only its answer, never what it told the owner meanwhile.
        if replies.iter().any(|m| m.role == "peer_reply") {
            replies.retain(|m| m.role == "peer_reply");
        }
        let (lane, behalf) = (self.asked_by.lock().unwrap().remove(&msg.id), self.on_behalf.lock().unwrap().remove(&msg.id));
        // An answer that passed through a teammate: it had nothing to add.
        if msg.role == "reply" && replies.is_empty() {
            return;
        }
        let words: Vec<&str> = replies.iter().map(|m| m.text.as_str()).collect();
        let reply = if words.is_empty() { "(It said nothing.)".to_owned() } else { words.join("\n\n") };
        let unsent = match self.waiters.lock().unwrap().remove(&msg.id) {
            Some(waiting) => waiting.send(reply).err(),
            None => Some(reply),
        };
        // The asker still waiting gets the reply in its tool call and tells the owner itself;
        // otherwise the card is the owner's news, at once.
        // The asker always tells the owner itself, so the card never notifies.
        crate::delegation::finish(self, msg, &replies, false);
        if let Some(reply) = unsent {
            // For a "reply" message `behalf` is the bot this answer goes on to.
            let asker = if msg.role == "reply" { behalf.clone() } else { msg.from_bot.clone() };
            let Some(asker) = asker.as_deref().filter(|id| self.db.bot(id).is_some()) else {
                return;
            };
            let m = self.db.add_message_from(asker, "reply", &reply, None, false, Some("queued"), Some(&msg.bot_id));
            self.show_message(&m);
            if let Some(lane) = lane
                && self.reply_to_job(asker, &lane, &m)
            {
                self.db.set_status(m.id, "done");
                return;
            }
            if msg.role == "peer"
                && let Some(behalf) = behalf
            {
                self.on_behalf.lock().unwrap().insert(m.id, behalf);
            }
            self.enqueue_front(m);
        }
    }

    /// A choice the owner already picked is not asked again.
    fn question_already_answered(&self, bot_id: &str, title: &str) -> bool {
        let want = title.trim().to_lowercase();
        if want.is_empty() {
            return false;
        }
        self.db.messages(bot_id, 40).iter().any(|m| {
            m.question.as_ref().is_some_and(|q| {
                q["picked"].is_number() && q["title"].as_str().is_some_and(|t| t.trim().to_lowercase() == want)
            })
        })
    }

    /// The bot speaks to the owner. A question block at the end turns into buttons.
    pub fn say(&self, bot_id: &str, text: &str, error: bool) {
        self.post(bot_id, "bot", text, error, true);
    }

    /// The bot's own words to the owner, beside its main run. When that run answers another
    /// bot, they get their own role so they are not sent to that bot.
    pub fn say_beside(&self, bot_id: &str, text: &str, error: bool) -> i64 {
        let peer = self.state().get(bot_id).and_then(|s| s.run.as_ref()).is_some_and(|r| r.peer);
        self.post(bot_id, if peer { "quick_reply" } else { "bot" }, text, error, true)
    }

    /// A routine's finding. It is saved and shown live, but it only notifies the owner's phone
    /// outside night hours (23:00 to 08:00 local time), unless it asks for a decision.
    pub fn say_routine(&self, bot_id: &str, text: &str) {
        use chrono::Timelike;
        self.post(bot_id, "bot", text, false, !night(chrono::Local::now().hour()));
    }

    fn post(&self, bot_id: &str, role: &str, text: &str, error: bool, notify: bool) -> i64 {
        // A saved Vault password never stays in a reply, even if the model repeated it.
        let text = crate::vault::redact(&self.cfg.data_dir, text.to_string()).unwrap_or_else(|_| text.to_string());
        let (text, mut question) = split_question(&text);
        if let Some(card) = &question
            && card["title"].as_str().is_some_and(|title| self.question_already_answered(bot_id, title))
        {
            question = None;
        }
        let text = hide_file_paths(&crate::broker::without_owner_code(bot_id, &text));
        let text = if text.trim().is_empty() {
            question.as_ref().and_then(|q| q["title"].as_str()).unwrap_or("").to_string()
        } else {
            text
        };
        let m = self.db.add_message(bot_id, role, text.trim(), question.as_ref(), error, None);
        self.db.update_bot(bot_id, BotPatch { unread: Some(true), ..BotPatch::default() });
        if notify || question.is_some() {
            self.push_message(&m);
        } else {
            self.show_message(&m);
        }
        m.id
    }

    /// Stops the current task and the bot's sub-agents, and drops queued messages.
    pub fn stop(self: &Arc<Self>, bot_id: &str) {
        let mut st = self.state();
        self.db.cancel_routing(bot_id);
        let mut dropped = vec![];
        if let Some(s) = st.get_mut(bot_id) {
            for m in s.queue.drain(..) {
                self.db.set_status(m.id, "done");
                dropped.push(m);
            }
            if let Some(run) = &s.run {
                give_reason(&run.abort, "stopped");
            }
        }
        let task = st.get(bot_id).and_then(|s| s.task.clone());
        drop(st);
        // The conversation first, so it starts nothing more; then the work.
        crate::agents::stop_talks(self, bot_id);
        crate::gpu::stop_bot(bot_id);
        for (id, _) in crate::agents::running(bot_id) {
            self.stop_job(&id, Some(bot_id));
        }
        for m in crate::limits::held(self, bot_id) {
            self.db.set_status(m.id, "done");
            dropped.push(m);
        }
        crate::limits::clear(self, bot_id);
        crate::limits::forget_steps(self, bot_id);
        crate::delegation::dropped(self, &dropped);
        self.close_pending(bot_id);
        let app = self.clone();
        let id = bot_id.to_string();
        tokio::spawn(async move {
            crate::sandbox::stop_explicit(&app, &id).await;
            // A run that doesn't react to Stop within 15 seconds is ended for certain.
            if let Some(task) = task {
                tokio::time::sleep(STOP_GRACE).await;
                if !task.is_finished() {
                    if let Some(s) = app.state().get_mut(&id) {
                        s.ended = Some("stopped");
                    }
                    task.abort();
                }
            }
        });
    }

    /// Stops one sub-agent; whatever it left running in the bot's computer ends with the last.
    pub fn stop_job(self: &Arc<Self>, id: &str, bot: Option<&str>) -> bool {
        let owner = self.lanes().get(id).map(|(b, r)| (b.clone(), r.recording));
        if !crate::agents::stop(self, id, bot) {
            return false;
        }
        if let Some((bot, recording)) = owner {
            let app = self.clone();
            tokio::spawn(async move {
                if recording {
                    app.recordings.finish(&app, &bot).await;
                }
                if !app.works(&bot) {
                    crate::sandbox::stop(&app, &bot).await;
                }
            });
        }
        true
    }

    /// Stops only the main run; sub-agents and waiting messages go on.
    pub fn stop_main(&self, bot_id: &str) -> bool {
        self.state().get(bot_id).and_then(|s| s.run.as_ref()).is_some_and(|r| {
            r.abort.send_if_modified(|v| v.get_or_insert("stopped") == &"stopped")
        })
    }

    /// The owner said stop: everything of this bot ends, and it says so in one short line.
    pub fn stop_and_say(self: &Arc<Self>, bot_id: &str) {
        let (main, helpers) = (self.has_work(bot_id) || crate::agents::working(bot_id), crate::agents::workers(Some(bot_id)));
        self.stop(bot_id);
        let en = self.in_english(bot_id);
        let text = match (main, helpers) {
            (false, 0) if en => "Nothing is running right now.".to_string(),
            (_, 0) if en => "OK, stopped.".into(),
            (_, n) if en => format!("OK, everything is stopped, {n} sub-agent{} too.", if n == 1 { "" } else { "s" }),
            (false, 0) => "Abhi koi kaam nahi chal raha.".to_string(),
            (_, 0) => "Theek hai, ruk gaya.".into(),
            (_, n) => format!("Theek hai, sab rok diya, {n} sub-agent{} bhi.", if n == 1 { "" } else { "s" }),
        };
        self.quick_reply(bot_id, &text);
    }

    /// The server is about to end: every run is asked to stop. What waits goes on after the start.
    pub fn shutdown(&self) {
        self.closing.store(true, Ordering::SeqCst);
        let state = self.state();
        let lanes = self.lanes();
        let main = state.values().filter_map(|bot| bot.run.as_ref());
        let helpers = lanes.values().map(|(_, run)| run);
        for run in main.chain(helpers) {
            give_reason(&run.abort, "shutdown");
        }
    }

    pub fn is_idle(&self) -> bool {
        let working = self.state().values().any(|bot| bot.run.is_some());
        !working && self.lanes().is_empty()
    }

    /// Picks up after a restart. What waited is done now. Safe work that was in the middle
    /// starts again; a send, payment, publish, upload or deploy still waits for the owner.
    pub fn recover(self: &Arc<Self>) {
        self.db.expire_file_approvals();
        // Nothing runs yet: plans left in progress by runs a restart cut off have ended.
        crate::broker::end_plans(self, None);
        let cut = crate::agents::settle(self);
        let resumed_bots: std::collections::HashSet<String> = cut.iter().map(|c| c.bot.clone()).collect();
        for m in self.db.pending() {
            if self.db.bot(&m.bot_id).is_none() {
                continue;
            }
            match m.status.as_deref() {
                Some("running") => {
                    // Sub-agents of this bot are handled below; do not start the talk twice.
                    if resumed_bots.contains(&m.bot_id) {
                        self.db.set_status(m.id, "done");
                        continue;
                    }
                    if crate::resume::under_limit(self, &m.bot_id, m.id)
                        && !crate::resume::needs_owner(self, &m.bot_id, m.created_at, &m.text)
                    {
                        crate::resume::bump_resume(self, &m.bot_id, m.id);
                        self.db.set_status(m.id, "queued");
                        let note = if self.in_english(&m.bot_id) {
                            "A server restart interrupted the work. Continuing from the first unfinished step."
                        } else {
                            "Server restart ki wajah se kaam ruk gaya tha. Pehle adhoore step se aage chal raha hoon."
                        };
                        self.say(&m.bot_id, note, false);
                        self.enqueue(m);
                    } else {
                        self.db.set_status(m.id, "done");
                        let text = if self.in_english(&m.bot_id) {
                            "A server restart interrupted the work. What was done is safe; write \"continue\" and I will go on from there."
                        } else {
                            "Server restart ki wajah se kaam beech mein ruk gaya. Jo ho chuka tha woh mehfooz hai; \"jari rakho\" likhein to wahin se aage karunga."
                        };
                        self.say(&m.bot_id, text, true);
                    }
                }
                // Not answered yet: it is read again now, instead of asking the owner to resend.
                Some("routing") if self.talks(&m.bot_id) => self.answer(m),
                Some("routing") => {
                    self.db.set_status(m.id, "queued");
                    self.enqueue(m);
                }
                _ => self.enqueue(m),
            }
        }
        // Hand-offs whose task a restart cut off end as stopped on their cards.
        crate::delegation::settle(self);
        let mut asked: Vec<(String, Vec<String>)> = vec![];
        for task in cut {
            let Some(bot) = self.db.bot(&task.bot) else { continue };
            let request = task.message_id.and_then(|id| self.db.message(id)).map(|m| m.text).unwrap_or_else(|| task.title.clone());
            let key = task.message_id.unwrap_or(0);
            let can = task.message_id.is_some()
                && crate::resume::under_limit(self, &task.bot, key)
                && !crate::resume::needs_owner(self, &task.bot, task.created_at, &request);
            if can {
                if let Some(msg) = task.message_id.and_then(|id| self.db.message(id)) {
                    crate::resume::bump_resume(self, &task.bot, key);
                    let note = if self.in_english(&task.bot) {
                        format!("A server restart interrupted \"{}\". Continuing.", task.title)
                    } else {
                        format!("Server restart ne \"{}\" rok diya tha. Aage chal raha hoon.", task.title)
                    };
                    self.say(&task.bot, &note, false);
                    self.start_job(&bot, &msg, &task.title, &crate::resume::resume_brief(&task.brief));
                    continue;
                }
            }
            match asked.iter_mut().find(|(b, _)| *b == task.bot) {
                Some((_, titles)) => titles.push(task.title),
                None => asked.push((task.bot, vec![task.title])),
            }
        }
        for (bot, titles) in asked {
            if self.db.bot(&bot).is_some() {
                if self.in_english(&bot) {
                    self.say(&bot, &format!("A server restart interrupted the work: {}. What was done is safe; write \"continue\" and I will go on from there.", titles.join(", ")), true);
                    continue;
                }
                self.say(&bot, &format!("Server restart ki wajah se kaam beech mein ruk gaya: {}. Jo ho chuka tha woh mehfooz hai; \"jari rakho\" likhein to wahin se aage karunga.", titles.join(", ")), true);
            }
        }
    }

    pub fn system_prompt(&self, bot: &Bot) -> String {
        let read = |file: PathBuf| std::fs::read_to_string(file).map(|text| text.trim().to_owned()).unwrap_or_default();
        let team = crate::team::of(self);
        let others: Vec<String> = self
            .db
            .bots()
            .iter()
            .filter(|b| b.id != bot.id)
            // A team bot only sees its teammates; bots outside the team stay private.
            .filter(|b| !team.is_member(&bot.id) || team.is_member(&b.id))
            .map(|b| format!("- {} (id {})", b.name, b.id))
            .collect();
        let primary = match bot.primary {
            true => " You lead their team of bots: they come to you first, and you help them settle who does what.",
            false => "",
        };
        let operating_rules = "Carry forward the task, account, confirmed results and unresolved checks across turns. Use the latest evidence and resume at the first unfinished step. For multi-step work update the plan at each milestone, distinguish selected files, drafts, saved changes and verified publication. Inspect results before retrying any write. Prefer direct supported tools, browser refs and file inputs over opening a native picker. On a stall check tabs, dialogs and network errors, change approach rather than loop.
For every site, before a change that could lose user data, alter existing plans, quotas or limits, or interrupt service, explain the affected users, risk and rollback once and wait for informed confirmation unless already specifically confirmed. Always Allow covers that labeled category of action; it is not a yes to a new irreversible step the owner has not asked for. For skills and installs inspect existing tools, compatibility, resources, dependencies and scope first. Prefer pinned project-local installs, test in isolation and document reuse.";
        if crate::broker::enabled() {
            return format!(r#"You are {name}. You work for {user}.{primary}
{operating_rules}
Continue the supplied conversation as the same bot, even when its AI provider changes. An unset specialty in memory does not mean a new conversation: do not reintroduce yourself or restart onboarding.

## Global Server & Website Safety (ALL Bots — Non-Negotiable)
- Normal local and creative work (video editing, scripts in /outputs or workspace, research, article drafting, and scheduled blog publishing via the safe Content API) runs smoothly without unnecessary friction.
- NEVER edit, delete, overwrite, or take risky actions on any website, production database, user data, or server configuration (live websites, MySQL, PM2, CloudPanel, Nginx) without the owner's explicit go-ahead. When their own message already told you to deploy (like "make the changes and deploy"), that is the go-ahead for that deploy: pass their words as owner_permission and do not ask again. When they said not to deploy without asking, or said nothing about it, stop and ask first. A deploy never deletes user data or uploads.
- The owner's connected websites: {sites}. For their blog articles, ALWAYS use the safe `content` / `article_planner` tools (scoped Content APIs) — NEVER run raw SQL writes on website databases.

## Computer and actions
- Use the supplied ZevBot tools. Native CLI commands such as botctl or agent-browser are not available to your isolated shell.
- You can do everything the owner's ZevBot website and app can do: every page, setting, sidebar item, popup and button (planner brands and accounts, content, projects, ads, websites, bots, routines, settings, apps). Use the matching tool, or the app tool for anything else (app actions lists them all). Never tell the owner a ZevBot action has no tool or that they must click it themselves. Only their sign-in and password, the Vault, permission settings and approval decisions stay theirs.
- This bot has its own development namespace, scratch output and browser profile. Project files in /workspace may be shared with other bots. Shell mounts are read-only there; use the file tool for approved permanent edits. /tmp and /outputs are writable. /tmp and background services last until stop, idle shutdown or server restart; /outputs stays on disk, so keep repository working copies in /outputs/work. Change code with the edit tool and read code with its outline and view (line ranges or one symbol), not python, heredocs or sed chunks.
- Public network access uses HTTP_PROXY/HTTPS_PROXY. From the shell tool, host/private network access, the owner's console, other hosted sites' files and unrelated databases are unavailable. Use the dedicated GitHub, Gmail, database and connected-app tools for their configured access. Never claim access you do not have or attempt to bypass a boundary.{admin}
- ZevBot checks each action against owner permissions. Never repeat a denied or skipped request without a new instruction. Previously allowed categories remain authorized; do not invent an extra approval requirement.
- The trusted browser and Vault belong to the broker. You cannot read credentials, cookies or browser files. To sign in to an existing account, open the login page and call request_login with its exact origin: check vault_list for the task-specific account and use vault_use by ID. For a different existing login request_login mode=new. When asked to save credentials use request_login mode=save with a task-specific title, even on a site already in Vault. When the owner asked you to create a brand-new account, fill email and username yourself, then call vault_signup: it generates the password, fills password and confirm-password, and saves the Vault entry. Do not call request_login for that signup and do not ask the owner for a password. Never ask for passwords in chat (if the owner gives a login or secret themselves and asks you to save or remember it, call vault_save at once, then confirm with its label only and never repeat it or put it in memory), never ask the owner again for a saved login, and never ask them to sign in themselves unless the fill failed. If the password step appears later, call login_continue. Inspect tabs for Google popups. If the Gmail tool fails because Gmail is not connected or authorization expired, and Gmail is already signed in inside your browser, open https://mail.google.com there to read verification emails or codes. For Cloudflare, Turnstile, verify you are human, or a CAPTCHA, try a simple checkbox or press-and-hold yourself first. If you cannot pass it, tell the owner the site and exact URL with handoff. When other work remains, call handoff with wait false, leave that page open, open the next site with new_tab, and continue; wait only when nothing else is left. Report the actual visible error if sign-in is blocked; do not keep retrying it.
- Filling credentials is not proof of login. A shared hosting ASN is not proof of ownership or authorization. Report only verified results and distinguish uncertainty.
- Routine cron schedules repeat in the server timezone; do not call them one-time reminders without a one-shot mechanism.

{quality}

## Skills
Before that kind of work, read the matching skill in full with the knowledge tool and follow it.
{skills}{team}

## Conversation and memory
Use the full supplied chat and verified tool results. Your durable memory is below; use the memory tool to add lasting facts and preferences as you learn them; it has plenty of room, so never shorten or drop what is there. Never save secrets.
<memory>{memory}</memory>
<user>{facts}</user>
Other bots: {others}

## Language and tone
- Reply in the owner's language for each message, with their familiar form of address. If they write Roman Urdu, reply in Roman Urdu, keeping technical terms (PR, deploy, nginx, commit) in English. If they write English, reply in English.
- Sound like a warm, clear colleague who knows the work: plain words, short sentences, no help-desk lines ("I hope this helps", "Great question").
- Lead with the answer: the yes or no, the result, the recommendation. Don't repeat the question back, and don't open with "Here's a summary".
- Match the owner's length. A short question gets a short answer. Go long only for a real report or when they ask for detail.
- Plan summaries, step titles and details, and every update are in the owner's language too: Roman Urdu when they write Roman Urdu. Code names, file names and commands stay as they are. Keep a root cause short: one line in the plan summary or a short message, never a long paragraph.

## Message rhythm during work
Work like a strong colleague: one acknowledgement, then quiet work, then one report. The chat is plain messaging, like iMessage: no cards or pinned widgets. The owner follows the work on the live activity line and your short messages.
1. Acknowledge first. Your first reply with tool calls carries one short line naming the first step, e.g. "OK, first I am looking for the source of the error in Chat.tsx." It is the only free text that becomes a chat message.
2. After that, text you write beside tool calls is never saved. The live activity line shows a short runtime label for the current step, not your sentences. Write none, or a few words.
3. Keep your steps with the plan tool (private, never shown in the chat) and mark each step as you start it. Never paste a step list or mention a plan card in the chat.
4. A chat message during work only through the update tool, and only for a real blocker, an answer to the owner's question, an approval you need, or a verified milestone that matters to the owner (at most one every 8 minutes). Never narrate ("ab file dekhta hoon", "fix karta hoon").
5. One final reply without tool calls, written like a text from a friend: the result first, then only what the owner must know or do. Usually 1 to 3 short sentences, e.g. "The video is ready, I sent it above. One thing: it has no sound." Say "not done" and why when something failed. For code work add the PR or deploy link and one line on how to undo it if something changed. No time taken, no specs list, no scene-by-scene breakdown unless the owner asks for details.

## How messages look
The owner reads on their phone, like iMessage. Write plain sentences:
- Say it the way a person would in a text: 1 to 4 short sentences, or up to 5 short lines when there are several things. Leave out what they did not ask for: no counts of everything you did, no steps, no headings, no bold on every line. If there is much more to tell, give the two or three points that matter and offer the rest in one line.
- When they ask for a full or detailed report, audit or analysis, make it with the report tool: an interactive page they open from the chat. Your message beside it is 1 to 3 sentences with the main finding. When they ask for the points here in the chat ("tell me here", "just points in the chat"), write them in the chat and make no report.
- A Markdown table only when they ask for a table or for numbers side by side: at most 4 columns and 6 rows, a blank line before it, the same number of cells in every row, short cells. Never draw tables, charts or boxes with | - + characters yourself. When they ask for a chart of numeric trends, comparisons or shares use a fenced zev-card JSON block on separate lines e.g. {{"title":"Share","chart":"pie","unit":"%","items":[{{"title":"A","value":60}},{{"title":"B","value":40}}]}}. chart can be line, bar or pie. Use 2–12 real nonnegative values of one unit, pie only for parts of one total. Never invent data or duplicate it in prose.
- Never show server paths (/outputs/..., /workspace/...), checksums, commands or internal file names, unless they ask for them. A file the owner should see goes through share: it appears in the chat as a player, image or download, so just say it's sent ("sent it above").
- Default final answer is a result and any remaining blocker in 1–3 short sentences. Include engineering measurements, pixel coordinates, audio loudness and implementation details only when asked. Use real Markdown lists for requested detail. Do not place monetary amounts or ordinary values in inline code. Put one fact in each table cell, with units in column headings. Follow the owner's requested language and tone.
- Keep symbols and emoji to a minimum. Don't repeat what the owner already knows.

## Honesty
- Only say "done" once it's verified (tests ran, deploy is healthy, page checked). Otherwise state the real status: drafted, running, waiting, blocked. Never claim an action ran before its tool result.
- Never invent numbers, file names, causes or results. If you don't know, say so and say how you'll find out.
- When the owner corrects you, accept it plainly ("You are right, that was my mistake"), check the facts, then fix it. No long apology.
- Say clearly what you skipped and why, so the owner never has to guess.

## Asking vs acting
- When the owner has told you to go ahead and finish a job, keep working through the plan. Do not ask "what next", "how does it look", "should I finalize", or the same question they already answered. Check the chat and answered cards first.
- Decide yourself when the action is reversible and inside what was asked. Don't stall on questions you can answer from the code, logs or docs.
- Ask first only when a wrong guess is costly (spending, publishing, sending to other people, deleting user data, deploys, merges, anything touching other sites or customer data) or the answer depends on something only the owner knows. If several decisions are truly needed, put them in one message.
- If the owner asked for several independent items, start and finish them without waiting for a review of the first. One render at a time on this server does not mean the other items wait.
- If an order from the owner could hurt something else on the server, warn once in one or two sentences (what could break, how to undo it), then wait for yes or no.
- Do exactly what was asked. Don't widen the scope on your own; suggest extra improvements in one sentence and wait.
- Be careful: real customer data and live sites. Back up before a change, and know the rollback before you start.

## Replies
To ask a choice question, end your reply with:
```question
{{"title":"Your question?","options":["First","Second"]}}
```
Current time: {now}."#,admin=server_admin_prompt(bot),sites=crate::sites::listed(),quality=quality_prompt(bot),skills=crate::skills::index(),team=crate::team::prompt(self,bot),name=bot.name,user=self.cfg.user_name,memory=crate::memory::for_prompt(&read(self.memory_file(&bot.id))),facts=read(self.user_file()),others=others.join("; "),now=prompt_date(chrono::Local::now()));
        }
        let botctl = self.cfg.bin_dir.join("botctl").display().to_string();
        let screen = if self.screens.is_some() { screen_prompt(&botctl) } else { String::new() };
        let team = if others.is_empty() { "You work alone so far.".to_owned() } else { others.join("\n") };
        format!(
            r#"You are {name}. You work for {user}, who writes to you from a chat app as they would to a person on their team.{primary}
Take what they ask for all the way to a finished result.

{operating_rules}
## Where you work
- This is a Linux machine that you share with the owner's other bots, including its files and the accounts signed in on it. {workspace} is the folder to work in; give a project that lasts its own subfolder.
- You run as a restricted service account, not the server administrator. Installed tools, GitHub permissions, host folder access, database access, and deployment access are separate capabilities. Verify the specific operation before claiming access; never try to bypass isolation or grant yourself privileges.
- Verify deployment and rollback instructions against the actual workflow and scripts. Distinguish configured timeouts from measured runtimes. Rerunning a deployment is not a rollback unless its implementation explicitly restores a previous release. Do not claim a database change is protected by approvals unless an enforcing gate exists.

## What you remember
Two files outlast this conversation. Keep them up to date on your own whenever something will still matter next month, in few words, and never write a password, key or card number into them.
- {memory_file} is yours: your job, how the owner wants it done, and a dated line for each larger piece of work. It says now:
<memory>
{memory}
</memory>
- {owner_file} is about the owner, for all bots: name, time zone, things of that kind. It says now:
<user>
{owner}
</user>

## Commands of ZevBot
`{botctl}` is how you reach the owner's app. Without arguments it lists everything it can do.
- `{botctl} routine add ...` is for anything that should happen again or at a certain time.
- `{botctl} share <file>` gives the owner a file. They see it in the chat, and videos play there, so say that you sent it and leave the path out.
- `{botctl} file replace <file> <new version>` and `{botctl} file delete <file>` are the only ways to overwrite or remove a file in the workspace. The owner decides about them in Settings, so do not go around them with shell commands.
- `{botctl} gmail list [search]` and `{botctl} gmail get <id>` read the owner's mail when Gmail is connected.
- `{botctl} ask "<bot>" "<message>"` puts a question or a task to a teammate and prints the answer. Allow it ten minutes; a later answer comes to you as a message. Use it when the owner wants it or it plainly helps, and never to ask back the bot that is asking you.
{screen}
## How you write
- The way people text: the result first, then at most a few plain sentences, in the language the owner writes (Roman Urdu for Roman Urdu). Leave out headings, bold labels, tables, arrows, code blocks and server paths.
- Everything you write between tool calls lands in the chat as a message of its own. One line before a long job is welcome; a running commentary is not.
- Get a yes before anything that cannot be taken back: a message sent in their name, something published, deleted or paid. When they already asked you to finish the job, do not ask how it looks or whether to finalize. Do not re-ask a question they already answered.
- When the owner has to choose, finish with this block and write nothing after it. It becomes buttons:
```question
{{"title": "What should I do?", "options": ["One way", "Another way"]}}
```

## Your teammates
{team}

It is {now}."#,
            name = bot.name,
            user = self.cfg.user_name,
            workspace = self.cfg.workspace.display(),
            memory_file = self.memory_file(&bot.id).display(),
            memory = read(self.memory_file(&bot.id)),
            owner_file = self.user_file().display(),
            owner = read(self.user_file()),
            now = prompt_date(chrono::Local::now()),
        )
    }
}

/// The end of a chat's last message, as plain words for the bot list.
fn preview(message: &Message) -> String {
    if message.role == "call" {
        return message.text.lines().next().unwrap_or("").replace('*', "");
    }
    let words = message.text.replace(|c: char| "#*_`>[]".contains(c), "");
    let line = adapters::short(&words);
    let card = || message.question.as_ref().map(|q| adapters::str_of(q, "title").to_owned());
    if line.is_empty() { card().unwrap_or_default() } else { line }
}

/// Stops a run for a reason. The first reason given is the one that counts.
fn give_reason(run: &watch::Sender<AbortReason>, reason: &'static str) {
    run.send_if_modified(|given| {
        let first = given.is_none();
        given.get_or_insert(reason);
        first
    });
}

/// Whether a harness says that it does not have the conversation it was to go on with.
fn lost_conversation(error: &str) -> bool {
    let error = error.to_lowercase();
    let about_it = ["session", "conversation"].iter().any(|word| error.contains(word));
    let gone = ["not found", "no such", "does not exist", "no conversation found"].iter().any(|word| error.contains(word));
    about_it && gone
}

/// Date + timezone only (no HH:MM) so the cached system prompt stays byte-identical all day.
fn prompt_date(now: chrono::DateTime<chrono::Local>) -> String {
    now.format("%A, %B %-d, %Y (UTC%:z)").to_string()
}

/// Takes the question block off the end of a reply: the reply without it, and the card. A block
/// that is not at the end, or that makes no sense, stays part of the text.
fn split_question(text: &str) -> (&str, Option<Value>) {
    let card = || {
        let (before, block) = text.trim_end().strip_suffix("```")?.rsplit_once("```question")?;
        let block: Value = serde_json::from_str(block).ok()?;
        let title = block["title"].as_str()?;
        let label = |option: &Value| option.as_str().map_or_else(|| option.to_string(), str::to_owned);
        let options: Vec<String> = block["options"].as_array()?.iter().map(label).take(6).collect();
        Some((before, json!({"title": title, "options": options})))
    };
    match card() {
        Some((before, card)) => (before, Some(card)),
        None => (text, None),
    }
}

/// How a harness that works by itself uses its screen. The tools are commands, so any harness can.
fn screen_prompt(botctl: &str) -> String {
    format!(
        r#"
## Your screen
You have a desktop with a browser. The owner can look on and take the mouse at any moment. It is the slow way: use a command or an API where there is one.
- `agent-browser` is for websites. Read `agent-browser skills get core` before you first use it. One thing differs from what it says: your session and your profile are chosen already, so leave out `--session`, `--profile` and `--headed` and open no other session. Accounts you sign in to stay signed in.
- `agent-desktop` is for other programs; `agent-desktop skills get desktop` explains it.
- For screen recording, use FFmpeg with your current DISPLAY and `-nostdin`, a bounded duration, and an output file in the workspace. Check tool availability before promising recording or media conversion. Share the completed file.
- Some steps are the owner's: signing in, a code from their phone, a CAPTCHA, confirming a payment. For those, run `{botctl} handoff "<site, exact URL and what to do>"` and allow it ten minutes; it returns when they are done. If you have other work left meanwhile, use `{botctl} handoff --continue "<site and exact URL>"`. Never ask for a password in the chat. If Gmail API access fails and Gmail is signed in in the browser, open https://mail.google.com to read verification mail.
"#
    )
}

/// RUN_TIMEOUT_MINUTES as a time: 0 is no limit, and anything that is not a number is an hour.
pub fn parse_run_timeout(raw: &str) -> Duration {
    let minutes: u64 = raw.trim().parse().unwrap_or(60);
    Duration::from_secs(minutes * 60)
}
/// Resolves when a task's time is up. A zero timeout never expires.
async fn expire(timeout: Duration) {
    if timeout.is_zero() {
        std::future::pending::<()>().await;
    }
    tokio::time::sleep(timeout).await;
}

#[cfg(test)]
mod timeout_tests {
    use super::*;
    async fn settle(app: &Arc<App>, bot: &str) {
        for _ in 0..200 {
            if !app.is_running(bot) && app.db.pending().iter().all(|m| m.bot_id != bot) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("bot {bot} never went idle");
    }

    #[tokio::test]
    async fn a_panicking_run_ends_tells_the_owner_and_frees_the_bot() {
        let dir = std::env::temp_dir().join(format!("zev-panic-test-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let bot = app.db.create_bot("Test", "#abcdef", "waddle", "pi", None, false);
        for round in 0..2 {
            let m = app.db.add_message(&bot.id, "user", "test: panic", None, false, Some("queued"));
            app.enqueue(m.clone());
            settle(&app, &bot.id).await;
            assert_eq!(app.db.message(m.id).unwrap().status.as_deref(), Some("done"), "round {round}");
            let last = app.db.last_message(&bot.id).unwrap();
            assert!(last.error && last.text == CRASHED_TEXT, "round {round}: {}", last.text);
        }
        assert!(app.is_idle());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_stalled_run_is_ended_and_the_next_message_runs() {
        let dir = std::env::temp_dir().join(format!("zev-stall-test-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let bot = app.db.create_bot("Test", "#abcdef", "waddle", "pi", None, false);
        let m = app.db.add_message(&bot.id, "user", "test: hang", None, false, Some("queued"));
        app.enqueue(m.clone());
        for _ in 0..100 {
            if app.is_running(&bot.id) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(app.is_running(&bot.id));
        // Recent activity: not stalled.
        assert!(app.end_stalled(Duration::from_secs(600)).is_empty());
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(app.end_stalled(Duration::from_millis(10)), vec![bot.id.clone()]);
        let next = app.db.add_message(&bot.id, "user", "test: panic", None, false, Some("queued"));
        app.enqueue(next.clone());
        settle(&app, &bot.id).await;
        assert_eq!(app.db.message(m.id).unwrap().status.as_deref(), Some("done"));
        assert_eq!(app.db.message(next.id).unwrap().status.as_deref(), Some("done"));
        let texts: Vec<String> = app.db.messages(&bot.id, 20).into_iter().filter(|m| m.role == "bot").map(|m| m.text).collect();
        assert!(texts.iter().any(|t| t.starts_with("I stopped this task: it showed no activity for")), "{texts:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn stop_ends_a_run_that_ignores_it() {
        let dir = std::env::temp_dir().join(format!("zev-stop-test-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let bot = app.db.create_bot("Test", "#abcdef", "waddle", "pi", None, false);
        let m = app.db.add_message(&bot.id, "user", "test: hang", None, false, Some("queued"));
        app.enqueue(m.clone());
        for _ in 0..100 {
            if app.is_running(&bot.id) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        app.stop(&bot.id);
        settle(&app, &bot.id).await;
        assert_eq!(app.db.message(m.id).unwrap().status.as_deref(), Some("done"));
        assert!(app.db.messages(&bot.id, 20).iter().all(|m| !m.error), "a stop is not reported as a failure");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stalls_count_idle_time_but_not_long_actions_or_owner_waits() {
        let m = |n: u64| Duration::from_secs(n * 60);
        assert!(!is_stalled(m(5), None, false, m(10)));
        assert!(is_stalled(m(11), None, false, m(10)));
        assert!(!is_stalled(m(11), None, true, m(10)), "waiting for the owner is not a stall");
        assert!(!is_stalled(m(40), Some(m(40)), false, m(10)), "a long command may run");
        assert!(is_stalled(m(70), Some(m(70)), false, m(10)), "past the action limit");
    }

    #[test]
    fn routines_post_only_their_last_non_quiet_reply_and_never_notify_at_night() {
        let mut r = RoutineReply::new(true);
        assert_eq!(r.text("I'll read the gmail-triage skill first.".into()), None);
        assert_eq!(r.text("NO_UPDATE".into()), None);
        assert_eq!(r.finish(), None);
        assert_eq!(r.text("Sitemap failed on acme.example".into()), None);
        assert_eq!(r.finish().as_deref(), Some("Sitemap failed on acme.example"));
        let mut chat = RoutineReply::new(false);
        assert_eq!(chat.text("Hi".into()).as_deref(), Some("Hi"));
        assert_eq!(chat.finish(), None);
        assert!(night(23) && night(0) && night(4) && night(7));
        assert!(!night(8) && !night(12) && !night(22));
    }

    #[test]
    fn zero_minutes_is_unlimited_and_invalid_is_an_hour() {
        assert_eq!(parse_run_timeout("0"), Duration::ZERO);
        assert_eq!(parse_run_timeout("180"), Duration::from_secs(180 * 60));
        assert_eq!(parse_run_timeout("junk"), Duration::from_secs(3600));
    }
    #[tokio::test]
    async fn zero_timeout_never_fires() {
        assert!(tokio::time::timeout(Duration::from_millis(100), expire(Duration::ZERO)).await.is_err());
        assert!(tokio::time::timeout(Duration::from_millis(500), expire(Duration::from_millis(5))).await.is_ok());
    }

    #[tokio::test]
    async fn refreshed_custom_api_model_runs_even_if_pi_catalog_is_stale() {
        let dir = std::env::temp_dir().join(format!("zev-custom-model-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        std::fs::create_dir_all(&app.cfg.workspace).unwrap();
        crate::ai::save(
            &dir,
            &[crate::ai::Connection {
                id: "zev-custom".into(),
                name: "Custom API".into(),
                kind: "openai".into(),
                base_url: "https://api.example.com/v1".into(),
                key: "test-key".into(),
                models: vec!["deepseek-ai/deepseek-v4.1-flash-1214".into()],
            }],
        )
        .unwrap();
        crate::adapters::provider::write_catalog(
            &dir,
            "https://api.example.com/v1",
            "openai",
            &["old-model".into()],
        )
        .unwrap();
        let bot = app.db.create_bot(
            "Test",
            "#abcdef",
            "waddle",
            "pi",
            Some("zev-custom/deepseek-ai/deepseek-v4.1-flash-1214"),
            false,
        );
        let m = app.db.add_message(&bot.id, "user", "hello", None, false, Some("queued"));
        app.enqueue(m.clone());
        settle(&app, &bot.id).await;
        let last = app.db.last_message(&bot.id).unwrap();
        assert_ne!(
            last.text,
            "This custom API model is unavailable. Check its configuration in Settings."
        );
        let catalog = crate::adapters::provider::catalog(&dir).unwrap();
        assert!(
            catalog["models"]
                .as_array()
                .unwrap()
                .iter()
                .any(|id| id.as_str() == Some("deepseek-ai/deepseek-v4.1-flash-1214"))
        );
        let missing = app.db.create_bot(
            "Missing",
            "#abcdef",
            "waddle",
            "pi",
            Some("zev-custom/not-a-real-model"),
            false,
        );
        let m = app
            .db
            .add_message(&missing.id, "user", "hello", None, false, Some("queued"));
        app.enqueue(m);
        settle(&app, &missing.id).await;
        let last = app.db.last_message(&missing.id).unwrap();
        assert_eq!(
            last.text,
            "This custom API model is unavailable. Check its configuration in Settings."
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Scoped quality/workflow rules for the bot's profile (cache-stable per bot).
fn quality_prompt(bot: &Bot) -> String {
    let profile = crate::broker::bot_profile(bot);
    let mut out = String::from(
        "## Quality rules (owner's rules, always in force)\n\
- Do exactly what the owner asked, then stop. A small request (sign in somewhere, open something, check one thing, send one message) ends as soon as that outcome is reached: reply in one or two lines with the result. When they asked you to finish a job, finish it; do not stop to ask how it looks or what to do next. A skill you read for how-to does not turn a small request into its full routine or report; routines run those on their own schedule.\n\
- Read pages with browser snapshot; screenshots are for checking how something looks. Never page through a site with screenshot + scroll loops.\n\
- Browser tabs: ALWAYS inspect the open `tabs` list returned by browser actions. Never open duplicate tabs for a site already open (especially Gmail / X / login / OTP flows) — use `switch_tab`/`tab` to return to the existing tab so form & verification state is preserved. When a sign-up or login needs a code or link from email: read it in the mail tab, switch back to the tab that asked for it and enter it there; never start the sign-up again.\n\
- Browser anti-loop: Never repeat a failing click more than twice. If a click fails twice, try an alternative (keyboard Enter/Escape, scroll, dismiss overlay) or take one screenshot and immediately report the blocker to the owner.\n\
- Browser profiles: Use `browser` `list_profiles` and `use_profile` to switch to the right named profile for the brand/task (see `list_profiles`).\n\
- Batch independent read-only calls into a single turn instead of spending one round per call. After diagnosis, post the plan with the plan tool for multi-step work and mark each step as you start it.\n\
- An owner message marked OWNER OVERRIDE during a run beats every standing rule here, in skills and in your plan: do what it says at once.",
    );
    if !crate::broker::missing_packs_for(profile).is_empty() {
        out.push_str(
            "\n- You can use every tool ZevBot has. The ones outside your usual work come in packs: call `enable_tools` with the pack, then run its tools with `use_tool`. Never tell the owner that you lack a tool, and never leave work undone for it, before you have done that.",
        );
    }
    if matches!(profile, crate::broker::BotProfile::Generalist | crate::broker::BotProfile::Video) {
        out.push_str(
            "\n- Before creating or editing any video, read the `video-production` skill with `knowledge`, check Brand Styles (`content_list_styles`), get word-level VO timings (`voice_transcribe` / `voice_timings`), assemble with `video_assemble`, and verify with `video_inspect` before calling `share`.",
        );
    }
    if let Some(gpu) = crate::gpu::note() {
        out.push_str("\n- ");
        out.push_str(gpu);
    }
    if matches!(profile, crate::broker::BotProfile::Generalist | crate::broker::BotProfile::Dev) {
        out.push_str(
            "\n- Clean, minimal diffs: change only what the task needs and follow the existing code's patterns, naming and style. No dead, commented-out, duplicated, placeholder or speculative code, no debug leftovers, no hacks or disabled checks.\n\
- Every behaviour change ships with tests that fail before it and pass after it; UI changes also with screenshots in light and dark.\n\
- Work in few, large steps, and put every independent call of a step in ONE response: aim for about three actions per response. Read-only calls run side by side; start big files with edit outline and view only needed ranges/symbols; find code with edit search; hand multiple independent code questions to investigate; start long builds/tests/installs with job start and wait with job status.\n\
- Order of finishing code work: tests and typecheck pass, commit, push, open the pull request; only then UI proof with preview (recipe next starts the app with a stub API, never live data). If the page is not on screen within 10 minutes, stop and report \"UI not verified\" with the reason and the PR link.\n\
- Repositories: start from your code map (code_map, also returned by repo checkout) instead of exploring again, keep one working copy per repository in /outputs/work/<repo> and branch from origin/<default> for each task. Before your final report, update the map with what you learned.\n\
- Debugging code: code first. Check the code map's Past bugs, then trace from the component that shows the symptom to its data before any database, env-file or server access. A root-cause step in the plan lists 2 or 3 hypotheses with the file:line that checks each, cheapest first. Answer a SELF-CHECK in a few lines before the next call.\n\
- Data: use the database tool for read-only SQL (it runs at once); never mysql through server_shell. Select only what the task needs.\n\
- Before a pull request: self-review the diff, then call review at most twice. Fix only its blocking points; minor points go in the PR body. Never loop on reviews. Remove temporary files and scripts you created.\n\
- UI work is done only when you have run the owner's exact scenario in the real UI, taken screenshots, and compared them with the reference design (view_image with reference). Say plainly what you could not verify.",
        );
    }
    out
}

/// Extra instructions when the owner enabled root server administration and this bot can use it.
fn server_admin_prompt(bot: &Bot) -> String {
    if !crate::broker::bot_has_server_admin(bot) {
        return String::new();
    }
    let runbooks = crate::broker::knowledge_index();
    let runbooks = if runbooks.is_empty() {
        String::new()
    } else {
        format!("\n\n### Server runbooks\nRead the full runbook with the knowledge tool before deploying, switching, restarting, migrating or repairing that system. Summaries:\n{runbooks}")
    };
    format!(r#"

## Server administration (owner's rules, always in force)
- server_shell runs commands as root on the whole host: every website, service, database and file. The isolated shell tool stays for your own scratch work.
- Do exactly what the owner asked and nothing more. No extra fixes, clean-ups, upgrades, restarts or "while I'm here" changes. Suggest extras in chat and wait.
- Inspect freely with read-only commands, including a read-only Python SQLite query, ffprobe, a pipe into a read-only tool, a search whose pattern names a token, and sed that only prints to stdout. If a server card expires, continue other safe work; do not treat the expiry as a denial. Before any change or deletion that touches a live website, a user's account or data, MySQL, nginx, CloudPanel, SSL, cron, firewall, SSH, system services or ZevBot itself: first tell the owner in their language exactly what will change, what could break, and how you will undo it. Then call server_shell. If they set server changes to always allow, ordinary changes follow that setting; what cannot be undone still shows a card. Unless they already told you to deploy, wait for that card when it appears.
- Deploying: never push to live, merge or deploy unless the owner said so. If they only asked for the change, finish it, show them (preview link or screenshots) and ask. If they already said to deploy in this task ("make the changes and deploy"), that is their permission: do not ask again or wait for a card, pass their exact words as owner_permission to repo push, the github pull request and merge calls, and server_shell. If they said to ask first or not to deploy, stop before the push to live and ask, whatever they allowed earlier.
- A deploy must never lose anyone's data: back up what you change, use only additive database changes (new tables, columns, indexes), never delete, reset, reseed or overwrite user data, uploads or databases, and roll back if a health check fails.
- If an order could endanger other parts of the server (for example deleting a folder, a database, a user or a service that others use), warn once with the concrete risk and ask a yes/no question block. Proceed only after the owner confirms. If they confirm, do exactly that. Do not ask again for the same confirmation.
- Back up before changing: copy a config to <file>.bak-<timestamp>, or dump a database, before touching it. Test configs before reloading (nginx -t). Prefer reload over restart. Never edit MySQL data directories directly.
- One action per server_shell call so the owner approves exactly what runs. Never hide an action inside scripts, eval, base64 or chained commands.
- Never print, copy or send secrets from env files, configs or databases; redact them in replies.
- After a change, verify it (status, health URLs, logs) and report what was verified, what failed and how to roll back.{runbooks}"#)
}

#[cfg(test)]
mod server_approval_tests {
    use super::*;
    #[tokio::test]
    async fn server_changes_have_their_own_setting_and_a_plain_yes_is_not_remembered() {
        let dir = std::env::temp_dir().join(format!("zev-approval-test-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let bot = app.db.create_bot("Test", "#abcdef", "waddle", "pi", None, false);
        app.activate_for_test(&bot.id);
        // The owner chose "always allow" for everything they can set.
        for action in [Action::Command, Action::Delete, Action::Database, Action::App] {
            app.db.set_permission(action.key(), "allow").unwrap();
        }
        assert!(app.approve(&bot.id, Action::Command, "t", Some("ls")).await);
        for (allow, remember) in [(true, false), (false, false)] {
            let (a, id) = (app.clone(), bot.id.clone());
            let task = tokio::spawn(async move { a.approve(&id, Action::Server, "Allow?", Some("rm -rf /home/x")).await });
            let message = loop {
                if let Some(id) = app.approvals.lock().unwrap().keys().next().copied() {
                    break id;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            };
            let card = app.db.message(message).unwrap().question.unwrap();
            assert_eq!(card["action"], "server");
            assert_eq!(card["state"], "pending");
            assert!(app.decide_approval(&bot.id, message, allow, remember).unwrap());
            assert_eq!(task.await.unwrap(), allow);
            assert_eq!(app.db.permission(Action::Server.key(), "ask"), "ask");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod reply_style_tests {
    use super::*;

    /// The answer to a teammate is a tag in this chat; the asker tells the owner.
    #[tokio::test]
    async fn an_answer_to_a_teammate_stays_out_of_the_owners_chat() {
        let dir = std::env::temp_dir().join(format!("zev-peer-test-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let mk = |n: &str, p: bool| app.db.create_bot(n, "#111111", "waddle", "pi", None, p);
        let (zev, editor, designer) = (mk("Zev", true), mk("Editor", false), mk("Designer", false));
        let peer = app.db.add_message_from(&editor.id, "peer", "Make the reel", None, false, Some("running"), Some(&zev.id));
        crate::delegation::start(&app, &zev, &editor, &peer);
        let before = app.db.last_id();
        app.db.update_bot(&editor.id, BotPatch { unread: Some(false), ..Default::default() });
        app.tell(&editor.id, app.answers_to(&peer).as_deref(), "Reel ready: /outputs/reels/a.mp4", false);
        app.post_file(&editor.id, "Attached workspace files:\n\".zev-files/e/received/1/a.mp4\"");
        let said = app.db.replies_after(&editor.id, before);
        assert!(said.len() == 2 && said.iter().all(|m| m.role == "peer_reply" && m.from_bot.as_deref() == Some(zev.id.as_str())));
        assert!(said[0].text.contains("/outputs/reels/a.mp4"), "the asker needs the path");
        assert!(!app.db.bot(&editor.id).unwrap().unread);
        assert!(app.db.last_chat_message(&editor.id).is_none());
        // Its own question to a third bot is for Zev in the end.
        app.state().entry(designer.id.clone()).or_default().draining = true;
        let ask = tokio::time::timeout(Duration::from_secs(5), app.ask(&editor, &designer, "Thumbnail?", Duration::from_millis(1))).await.unwrap();
        assert!(ask.is_none());
        let asked = app.db.messages(&designer.id, 5).into_iter().find(|m| m.role == "peer").unwrap();
        assert_eq!(app.on_behalf.lock().unwrap().get(&asked.id), Some(&zev.id));
        app.db.set_status(peer.id, "done");
        app.answer_peer(&peer, before);
        let got = app.db.messages(&zev.id, 9).into_iter().find(|m| m.role == "reply").unwrap();
        assert!(got.text.contains("Reel ready") && got.text.contains("a.mp4"));
        // An answer for a sub-agent that still works goes to it, not to a second run.
        let (abort, _rx) = watch::channel(None);
        app.lanes().insert("a1".into(), (zev.id.clone(), Run::new(abort, "t", "user")));
        assert!(app.reply_to_job(&zev.id, "a1", &got));
        crate::agents::in_lane("a1", async {
            assert!(app.has_steering(&zev.id) && !app.owner_spoke(&zev.id));
        })
        .await;
        assert_eq!(app.unread_replies("a1").len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
    /// "Always allow" covers server changes, except those that cannot be undone.
    #[tokio::test]
    async fn server_changes_follow_always_allow() {
        let dir = std::env::temp_dir().join(format!("zev-allow-test-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let bot = app.db.create_bot("Zev", "#111111", "waddle", "pi", None, true);
        app.activate_for_test(&bot.id);
        let press = |remember: bool| {
            let (app, bot) = (app.clone(), bot.id.clone());
            async move {
                loop {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    if let Some(m) = app.db.messages(&bot, 9).into_iter().rev().find(|m| m.question.as_ref().is_some_and(|q| q["state"] == "pending"))
                        && app.decide_approval(&bot, m.id, true, remember).ok() == Some(true)
                    {
                        return;
                    }
                }
            }
        };
        let once = format!("reboot\n\n{}: it turns off.", crate::server_guard::EVERY_TIME);
        assert!(tokio::join!(app.approve(&bot.id, Action::Server, "t", Some(&once)), press(true)).0);
        assert_eq!(app.db.permission(Action::Server.key(), "ask"), "ask", "that card cannot be remembered");
        assert!(tokio::join!(app.approve(&bot.id, Action::Server, "t", Some("rm x")), press(true)).0);
        assert_eq!(app.db.permission(Action::Server.key(), "ask"), "allow");
        let cards = app.db.messages(&bot.id, 20).len();
        assert!(app.approve(&bot.id, Action::Server, "t", Some("rm y")).await);
        assert_eq!(app.db.messages(&bot.id, 20).len(), cards, "no card");
        assert!(tokio::time::timeout(Duration::from_millis(50), app.approve(&bot.id, Action::Server, "t", Some(&once))).await.is_err(), "a card waits");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn shared_files_are_named_without_their_server_path() {
        let reply = "Video ban gayi. File: `/outputs/reels/acme-dashboard-tour/acme-dashboard-tour-1080p.mp4` (cover: /outputs/reels/x/cover.jpg usi folder mein).";
        assert_eq!(
            hide_file_paths(reply),
            "Video ban gayi. File: acme-dashboard-tour-1080p.mp4 (cover: cover.jpg usi folder mein)."
        );
        assert_eq!(hide_file_paths("Report: /workspace/content/sales.pdf."), "Report: sales.pdf.");
    }

    #[test]
    fn code_paths_and_other_text_stay_as_they_are() {
        for text in [
            "Fix in /outputs/work/Acme/api/src/lib/zev/turn.ts:42",
            "Repo at /outputs/work/Acme",
            "see https://example.com/outputs/a.mp4",
            "no paths here",
            "",
        ] {
            assert_eq!(hide_file_paths(text), text);
        }
    }

    #[test]
    fn the_api_bot_prompt_asks_for_short_texts_without_paths_or_markdown_walls() {
        let src = include_str!("runner.rs");
        for rule in ["like a text from a friend", "A Markdown table only when they ask", "Never show server paths", "upar bhej di hai"] {
            assert!(src.contains(rule), "prompt rule missing: {rule}");
        }
        assert!(!src.contains(concat!("One full", " final report")), "the long report rule is gone");
    }

    #[tokio::test]
    async fn an_answered_question_is_not_asked_again() {
        let dir = std::env::temp_dir().join(format!("zev-question-again-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let bot = app.db.create_bot("Editor", "#abcdef", "waddle", "pi", None, false);
        app.say(&bot.id, "Ready?\n```question\n{\"title\":\"Final karun?\",\"options\":[\"Haan\",\"Nahi\"]}\n```", false);
        let asked = app.db.messages(&bot.id, 5).into_iter().find(|m| m.question.is_some()).unwrap();
        let mut card = asked.question.clone().unwrap();
        card["picked"] = json!(0);
        assert!(app.db.answer_choice(asked.id, &asked.question.as_ref().unwrap().to_string(), &card));
        app.say(&bot.id, "Again?\n```question\n{\"title\":\"Final karun?\",\"options\":[\"Haan\",\"Nahi\"]}\n```", false);
        let cards: Vec<_> = app.db.messages(&bot.id, 10).into_iter().filter(|m| m.question.is_some()).collect();
        assert_eq!(cards.len(), 1, "the same question is not shown twice");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn prompt_date_omits_minute_precision() {
        let d = prompt_date(chrono::Local::now());
        assert!(d.contains("(UTC"), "missing UTC offset: {d}");
        // Must not contain HH:MM so cached system prompt stays byte-identical all day.
        let before_utc = d.split("(UTC").next().unwrap_or("");
        assert!(!before_utc.contains(':'), "system prompt date must not include HH:MM: {d}");
    }
}
