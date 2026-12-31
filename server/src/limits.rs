//! An AI account that reached its usage limit is a pause, not an error (ADR 0047).
//!
//! The bot says so in a normal message, the unfinished request is kept, and once the limit is back
//! the bot says that too and continues by itself. Kept in the database, so a restart loses nothing.
use crate::{AppState, db::Message, runner::App};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const KEY: &str = "limit_pauses";
/// When the account does not say when it is back, ask again after this long, then less often.
const PROBE: u64 = 15 * 60;
/// Requests kept per bot; the newest matter most.
const KEEP: usize = 5;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Pause {
    /// The unfinished requests, oldest first.
    messages: Vec<i64>,
    /// Work for a teammate that stopped here: it starts again, and its answer goes out then.
    #[serde(default)]
    peers: Vec<i64>,
    /// Unix seconds to look again.
    at: u64,
    /// Whether the account itself named that time.
    known: bool,
    tries: u32,
}

/// The last limit each bot's model calls hit in the current run: when it is back, if known.
fn hits() -> &'static Mutex<HashMap<String, (String, Option<u64>)>> {
    static HITS: OnceLock<Mutex<HashMap<String, (String, Option<u64>)>>> = OnceLock::new();
    HITS.get_or_init(Default::default)
}
static LOCK: Mutex<()> = Mutex::new(());

fn load(app: &App) -> BTreeMap<String, Pause> {
    serde_json::from_str(&app.db.permission(KEY, "{}")).unwrap_or_default()
}

fn change<T>(app: &App, f: impl FnOnce(&mut BTreeMap<String, Pause>) -> T) -> T {
    let _guard = LOCK.lock().unwrap();
    let mut all = load(app);
    let before = all.clone();
    let out = f(&mut all);
    if all != before {
        let _ = app.db.set_permission(KEY, &serde_json::to_string(&all).unwrap_or_default());
    }
    out
}

/// A model call of this bot was refused because of the limit.
pub fn hit(bot: &str, model: &str, resets_at: Option<u64>) {
    hits().lock().unwrap().insert(bot.into(), (model.into(), resets_at));
}

/// Whether the current run was refused because of the limit: what it said before that is no answer.
pub fn was_hit(bot: &str) -> bool {
    hits().lock().unwrap().contains_key(bot)
}

/// Whether this work for a teammate waits for the limit.
pub fn holds(app: &App, bot: &str, message: i64) -> bool {
    load(app).get(bot).is_some_and(|p| p.peers.contains(&message))
}

/// Work for teammates that waits here, when the owner stops the bot.
pub fn held(app: &App, bot: &str) -> Vec<Message> {
    load(app).get(bot).map(|p| p.peers.iter().filter_map(|m| app.db.message(*m)).collect()).unwrap_or_default()
}

/// More teammates' answers that the stopped run was reading.
pub fn also(app: &App, bot: &str, with: i64, more: &[i64]) -> bool {
    change(app, |all| match all.get_mut(bot).filter(|p| p.messages.contains(&with)) {
        Some(p) => {
            p.messages.extend(more.iter().filter(|m| **m != with));
            true
        }
        None => false,
    })
}

/// Messages whose work begins a second time after a limit.
fn begun() -> &'static Mutex<std::collections::HashSet<i64>> {
    static AGAIN: OnceLock<Mutex<std::collections::HashSet<i64>>> = OnceLock::new();
    AGAIN.get_or_init(Default::default)
}
pub fn begins_again(message: i64) -> bool {
    begun().lock().unwrap().remove(&message)
}

/// Steps of a run kept per bot this long at most.
const STEPS_KEPT: Duration = Duration::from_secs(14 * 86_400);

fn steps_dir(app: &App, bot: &str) -> std::path::PathBuf {
    app.bot_dir(bot).join("paused")
}

/// The steps kept for a message, when one run alone was cut off while working on it: with
/// several, nobody can tell which run goes on with which.
fn kept(app: &App, bot: &str, message: i64) -> Option<std::path::PathBuf> {
    let mut found = std::fs::read_dir(steps_dir(app, bot)).ok()?.flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&format!("{message}-"))));
    let one = found.next()?;
    found.next().is_none().then_some(one)
}

/// Keeps what a run did and read before the limit cut it off, so that it goes on from there and
/// does not find everything out again.
pub fn keep_steps(app: &App, bot: &str, message: i64, steps: &[serde_json::Value]) {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    if steps.is_empty() {
        return;
    }
    let dir = steps_dir(app, bot);
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir);
    for old in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        if old.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e > STEPS_KEPT)) {
            let _ = std::fs::remove_file(old.path());
        }
    }
    let path = dir.join(format!("{message}-{}.json", crate::agents::lane().unwrap_or_else(|| "main".into())));
    let saved = serde_json::to_vec(steps).map_err(|e| e.to_string()).and_then(|bytes| {
        let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&path).map_err(|e| e.to_string())?;
        std::io::Write::write_all(&mut file, &bytes).map_err(|e| e.to_string())
    });
    if let Err(e) = saved {
        let _ = std::fs::remove_file(&path);
        eprintln!("bot {bot}: could not keep the steps before the limit: {e}");
    }
}

/// The steps kept for this message, once.
pub fn take_steps(app: &App, bot: &str, message: i64) -> Option<Vec<serde_json::Value>> {
    let path = kept(app, bot, message)?;
    let steps = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let _ = std::fs::remove_file(path);
    steps
}

/// The owner stopped the work: nothing goes on from there.
pub fn forget_steps(app: &App, bot: &str) {
    let _ = std::fs::remove_dir_all(steps_dir(app, bot));
}

pub fn fresh(bot: &str) {
    hits().lock().unwrap().remove(bot);
}

fn name(model: &str) -> &str {
    match model.split('/').next().unwrap_or("") {
        "claude" => "Claude",
        "codex" => "Codex",
        "antigravity" => "Antigravity",
        _ => "AI",
    }
}

/// "2 ghante 10 minute" / "2 hours 10 minutes"; the owner's clock may differ from the server's.
fn wait_text(seconds: u64, en: bool) -> String {
    let minutes = seconds.div_ceil(60).max(1);
    let (d, h, m) = (minutes / 1440, minutes % 1440 / 60, minutes % 60);
    let part = |n: u64, one: &str, many: &str| (n > 0).then(|| format!("{n} {}", if n == 1 { one } else { many }));
    let parts = if en {
        [part(d, "day", "days"), part(h, "hour", "hours"), part(if d > 0 { 0 } else { m }, "minute", "minutes")]
    } else {
        [part(d, "din", "din"), part(h, "ghanta", "ghante"), part(if d > 0 { 0 } else { m }, "minute", "minute")]
    };
    parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
}

fn paused_text(model: &str, wait: Option<u64>, en: bool) -> String {
    let who = name(model);
    match (wait, en) {
        (Some(s), false) => format!("{who} ki limit khatam ho gayi hai. Jo kaam ho chuka hai wo mehfooz hai. Limit taqreeban {} mein wapas aayegi, phir main aap ko bata kar yahin se aage shuru kar dunga.", wait_text(s, false)),
        (None, false) => format!("{who} ki limit khatam ho gayi hai. Jo kaam ho chuka hai wo mehfooz hai. Limit wapas aate hi main aap ko bata kar yahin se aage shuru kar dunga."),
        (Some(s), true) => format!("The {who} limit is used up. The work done so far is safe. The limit is back in about {}; I will tell you then and continue from here.", wait_text(s, true)),
        (None, true) => format!("The {who} limit is used up. The work done so far is safe. I will tell you as soon as it is back and continue from here."),
    }
}

/// Called when a run ended with an error. True when it was the limit: the owner got a normal
/// message and the work is kept for later.
pub fn pause(app: &App, bot: &str, msg: &Message, now: u64) -> bool {
    let Some((model, resets_at)) = hits().lock().unwrap().get(bot).cloned() else { return false };
    let resets_at = resets_at.filter(|t| *t > now && *t < now + 14 * 86_400);
    let for_mate = app.answers_to(msg).is_some();
    let mut told = false;
    let already = change(app, |all| {
        let already = all.contains_key(bot);
        told = all.get(bot).is_some_and(|p| p.messages.contains(&msg.id) || p.peers.contains(&msg.id));
        let p = all.entry(bot.into()).or_insert(Pause { messages: vec![], peers: vec![], at: 0, known: false, tries: 0 });
        // A "resume" that hit the limit again keeps the requests it was resuming.
        if for_mate {
            if !p.peers.contains(&msg.id) {
                p.peers.push(msg.id);
            }
        } else if msg.role != "resume" && !p.messages.contains(&msg.id) {
            p.messages.push(msg.id);
            let extra = p.messages.len().saturating_sub(KEEP);
            p.messages.drain(..extra);
        }
        p.known = resets_at.is_some();
        // A few seconds late, so the account really is open again.
        p.at = resets_at.map(|t| t + 20).unwrap_or(now + PROBE * (1 << p.tries.min(2)));
        p.tries += 1;
        if p.messages.is_empty() && p.peers.is_empty() {
            all.remove(bot);
        }
        already
    });
    // The owner hears it once per pause: not again for a routine, for a second request of a
    // teammate that was waiting, or for several sub-agents on one message.
    if told || already && msg.role != "user" {
        return true;
    }
    let en = app.in_english(bot);
    app.say(bot, &paused_text(&model, resets_at.map(|t| t - now), en), false);
    true
}

/// Stop, or a deleted bot: nothing continues by itself.
pub fn clear(app: &App, bot: &str) {
    change(app, |all| all.remove(bot));
}

/// A run of this bot worked, so the limit is back early or it has another model.
pub fn working_again(app: &App, bot: &str, now: u64) {
    change(app, |all| {
        if let Some(p) = all.get_mut(bot) {
            p.at = p.at.min(now);
        }
    });
}

/// What the bot is told when it continues.
fn resume_prompt(messages: &[Message]) -> String {
    let list: Vec<String> = messages
        .iter()
        .map(|m| {
            let text: String = m.text.chars().take(6000).collect();
            match m.role.as_str() {
                "routine" => format!("- (scheduled routine) {text}"),
                "agent" => format!("- (your sub-agent reported, maybe cut off by the same limit) {text}"),
                "reply" => format!("- (another bot answered you) {text}"),
                _ => format!("- {text}"),
            }
        })
        .collect();
    format!(
        "(ZevBot, not the owner: the AI usage limit had stopped your work and is back now. The owner was already told that you are continuing, so do not say it again.) Continue the unfinished work below from the first unfinished step. First check what is already done (the chat, your plan, files, browser tabs, running jobs) and never repeat a finished action such as a post, an email, a purchase, a push or a deploy. If the owner wrote something newer in the chat, that decides; if they cancelled this or it is already finished, reply with exactly {}.\n\nUnfinished:\n{}",
        crate::team::QUIET,
        list.join("\n")
    )
}

pub fn start(app: AppState) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(20)).await;
            for (bot, p) in load(&app) {
                if p.at <= crate::owner_auth::now() {
                    resume(&app, &bot, p).await;
                }
            }
        }
    });
}

async fn resume(app: &Arc<App>, id: &str, p: Pause) {
    let Some(bot) = app.db.bot(id) else { return clear(app, id) };
    if app.works(id) || app.has_work(id) {
        return; // the owner is already working with it; look again soon
    }
    // One tiny question tells for certain whether the account answers again.
    fresh(id);
    let answered = crate::broker::quick(app, &bot, "limit_check", "Reply with OK.", "Are you there?", 50, Duration::from_secs(40)).await.is_some();
    let again = hits().lock().unwrap().remove(id).and_then(|(_, t)| t);
    if app.works(id) || load(app).get(id) != Some(&p) {
        return; // the owner wrote or pressed Stop meanwhile
    }
    let now = crate::owner_auth::now();
    if !answered {
        change(app, |all| {
            if let Some(p) = all.get_mut(id) {
                p.at = again.filter(|t| *t > now).unwrap_or(now + PROBE * (1 << p.tries.min(2)));
                p.tries += 1;
            }
        });
        return;
    }
    clear(app, id);
    let messages: Vec<Message> = p.messages.iter().filter_map(|m| app.db.message(*m)).collect();
    let peers: Vec<Message> = p.peers.iter().filter_map(|m| app.db.message(*m)).collect();
    if messages.is_empty() && peers.is_empty() {
        return;
    }
    let en = app.in_english(id);
    app.say(id, if en { "The limit is back. I am continuing where I stopped." } else { "Limit wapas aa gayi hai. Kaam wahin se aage shuru kar raha hun." }, false);
    for m in peers {
        begun().lock().unwrap().insert(m.id);
        app.db.set_status(m.id, "queued");
        app.enqueue(m);
    }
    if messages.is_empty() {
        return;
    }
    let m = app.db.add_message(id, "resume", &resume_prompt(&messages), None, false, Some("queued"));
    // One unfinished request goes on with its own steps.
    let mut with_steps = p.messages.iter().filter_map(|old| kept(app, id, *old));
    if let (Some(path), None) = (with_steps.next(), with_steps.next()) {
        let _ = std::fs::rename(&path, path.with_file_name(format!("{}-main.json", m.id)));
    }
    app.enqueue(m);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn work_for_a_teammate_is_paused_not_done() {
        let dir = std::env::temp_dir().join(format!("zev-limits-test-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let zev = app.db.create_bot("Zev", "#abcdef", "waddle", "pi", None, false);
        let editor = app.db.create_bot("Editor", "#abcdef", "waddle", "pi", None, false);
        let peer = app.db.add_message_from(&editor.id, "peer", "make the film", None, false, None, Some(&zev.id));
        let d = crate::delegation::start(&app, &zev, &editor, &peer);
        crate::delegation::running(&app, &peer);
        hit(&editor.id, "claude/opus", Some(5000));
        assert!(was_hit(&editor.id));
        assert!(pause(&app, &editor.id, &peer, 1000));
        assert!(holds(&app, &editor.id, peer.id));
        crate::delegation::waits(&app, &peer);
        let d = app.db.delegation(d.id).unwrap();
        assert_eq!(d.status, "queued");
        assert_eq!(crate::delegation::view(&app, &d)["status"], "paused");
        assert_eq!(app.db.message(d.card_msg.unwrap()).unwrap().question.unwrap()["status"], "paused");
        assert_eq!(held(&app, &editor.id).len(), 1);
        crate::delegation::running(&app, &peer);
        let d = crate::delegation::view(&app, &app.db.delegation(d.id).unwrap());
        assert_eq!((&d["status"], &d["summary"]), (&serde_json::json!("running"), &serde_json::json!("")));
        clear(&app, &editor.id);
        assert!(held(&app, &editor.id).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_used_up_limit_is_a_calm_message_and_the_work_is_kept() {
        let dir = std::env::temp_dir().join(format!("zev-limits-test-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let bot = app.db.create_bot("Test", "#abcdef", "waddle", "pi", None, false);
        let ask = app.db.add_message(&bot.id, "user", "yar meri report bana do aur bhej do", None, false, None);
        assert!(!pause(&app, &bot.id, &ask, 1000), "an ordinary error is not a pause");

        hit(&bot.id, "claude/opus", Some(1000 + 2 * 3600 + 600));
        assert!(pause(&app, &bot.id, &ask, 1000));
        let said = app.db.last_message(&bot.id).unwrap();
        assert!(!said.error);
        assert!(said.text.starts_with("Claude ki limit") && said.text.contains("2 ghante 10 minute"), "{}", said.text);
        assert_eq!(load(&app)[&bot.id].messages, vec![ask.id]);
        assert!(load(&app)[&bot.id].known);

        // A routine in the same pause is kept but says nothing new.
        let routine = app.db.add_message(&bot.id, "routine", "check mail", None, false, None);
        hit(&bot.id, "claude/opus", None);
        assert!(pause(&app, &bot.id, &routine, 1100));
        assert_eq!(app.db.last_message(&bot.id).unwrap().id, said.id);
        assert_eq!(load(&app)[&bot.id].messages, vec![ask.id, routine.id]);
        assert!(load(&app)[&bot.id].at > 1100);

        working_again(&app, &bot.id, 1200);
        assert_eq!(load(&app)[&bot.id].at, 1200);
        clear(&app, &bot.id);
        assert!(!load(&app).contains_key(&bot.id));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn the_steps_before_a_limit_are_there_once_afterwards() {
        let dir = std::env::temp_dir().join(format!("zev-limits-test-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let steps = vec![serde_json::json!({"role":"assistant","content":"read hero.js"})];
        assert!(take_steps(&app, "b", 7).is_none());
        keep_steps(&app, "b", 7, &steps);
        keep_steps(&app, "b", 70, &steps);
        assert_eq!(take_steps(&app, "b", 7), Some(steps.clone()));
        assert!(take_steps(&app, "b", 7).is_none(), "only once");
        keep_steps(&app, "b", 8, &steps);
        crate::agents::in_lane("x", async { keep_steps(&app, "b", 8, &steps) }).await;
        assert!(take_steps(&app, "b", 8).is_none(), "two runs on one message");
        forget_steps(&app, "b");
        assert!(take_steps(&app, "b", 70).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn waiting_times_read_naturally() {
        assert_eq!(wait_text(30, true), "1 minute");
        assert_eq!(wait_text(3600, false), "1 ghanta");
        assert_eq!(wait_text(3 * 86_400 + 3600, true), "3 days 1 hour");
    }

    #[test]
    fn the_resumed_run_knows_the_work_and_never_shows_as_a_message() {
        let dir = std::env::temp_dir().join(format!("zev-limits-test-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let bot = app.db.create_bot("Test", "#abcdef", "waddle", "pi", None, false);
        let ask = app.db.add_message(&bot.id, "user", "make seven posts", None, false, None);
        let text = resume_prompt(&[ask]);
        assert!(text.contains("make seven posts") && text.contains("never repeat"));
        app.db.add_message(&bot.id, "resume", &text, None, false, None);
        assert_eq!(app.db.last_message(&bot.id).unwrap().text, "make seven posts");
        let _ = std::fs::remove_dir_all(dir);
    }
}
