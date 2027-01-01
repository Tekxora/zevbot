//! Heavy work of any bot on the owner's Colab GPU instead of this server's CPUs.
//!
//! A job packs the project's files inside the bot's own computer, sends them to one Colab machine
//! (`colab.rs`) at the same paths, runs the command there and brings the results back to the same
//! paths. One job runs at a time. The machine stays on a few minutes for the next try, then turns
//! off, so no units are spent on an idle GPU. Ids start with "g" (sandbox ids are hex, host ids "h").

use crate::{
    AppState,
    colab::{self, Machine},
    hostjobs::State,
};
use futures_util::{StreamExt, TryStreamExt};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const SETUP: &str = include_str!("gpu/setup.sh");
const PACK: &str = include_str!("gpu/pack.py");
const MACHINE: &str = include_str!("gpu/machine.py");
/// A machine without work turns off after this long.
const IDLE: Duration = Duration::from_secs(4 * 60);
/// After Colab refuses a machine, work stays on the server this long before the GPU is tried again.
const REST: Duration = Duration::from_secs(30 * 60);
/// Past its time a command that still writes goes on: it is looked at again after this long, and
/// ended when it wrote nothing for as long, or after `LONGEST`.
const QUIET: Duration = Duration::from_secs(15 * 60);
const LONGEST: Duration = Duration::from_secs(8 * 3600);
const SEND_LIMIT: u64 = 4 << 30;
const RESULT_LIMIT: u64 = 6 << 30;
const PIECE: u64 = 12 << 20;
const STREAMS: usize = 8;
const LOG_BYTES: usize = 6000;

struct Job {
    bot: String,
    /// The sub-agent that started it, if one did.
    lane: Option<String>,
    phase: String,
    log: String,
    exit: Option<i64>,
    running: bool,
    stop: bool,
    started: u64,
    begun: Instant,
    /// When the present phase began.
    phase_at: Instant,
    ended: Option<Instant>,
}

struct Holder {
    machine: Machine,
    bot: String,
    used: Instant,
    /// Seconds already added to the month's use.
    recorded: u64,
    ready: bool,
}

static JOBS: Mutex<BTreeMap<String, Job>> = Mutex::new(BTreeMap::new());
/// The one machine; a running job holds the lock.
static MACHINE_ON: tokio::sync::Mutex<Option<Holder>> = tokio::sync::Mutex::const_new(None);
static REFUSED: Mutex<Option<Instant>> = Mutex::new(None);

fn jobs() -> std::sync::MutexGuard<'static, BTreeMap<String, Job>> {
    JOBS.lock().unwrap_or_else(|e| e.into_inner())
}

fn with<T>(id: &str, f: impl FnOnce(&mut Job) -> T) -> Option<T> {
    jobs().get_mut(id).map(f)
}

pub fn is_gpu(id: &str) -> bool {
    id.starts_with('g') && crate::jobs::valid_id(id)
}

/// Whether heavy renders belong on the GPU now: connected, switched on and not just refused.
pub fn usable() -> bool {
    colab::ready() && !REFUSED.lock().unwrap().is_some_and(|t| t.elapsed() < REST)
}

/// A new sign-in clears an earlier refusal.
pub fn forgive() {
    *REFUSED.lock().unwrap() = None;
}

pub fn tool() -> Value {
    crate::broker::function(
        "gpu",
        "Run heavy work on the owner's cloud GPU (Google Colab: NVIDIA GPU, 12 CPUs, 50 GB memory) instead of this server. ALWAYS use it for video renders, frame-by-frame browser or three.js/WebGL renders, Remotion, Blender, AI models (upscaling, speech, image or video models) and any encode or computation that would take more than about 2 minutes here; it is often 20 to 40 times faster. Small stills and quick edits stay in shell. run sends files (folders or files under /outputs or /workspace, by full path, everything the command reads; linked folders come along) to the machine at the SAME paths, runs command there with bash in cwd, then brings outputs (files, folders or globs under /outputs) back to the same paths. It returns an id at once; you are told when it ends, and status with that id and wait 600 blocks until then. A big project takes a few minutes to pack and send and a long render up to an hour: that is normal, never a reason to stop it, start it again or write to the owner. Let the command print its progress (no `| tail`). Send only what the command needs: not old renders, recordings or whole kits you do not use. The machine has ffmpeg (h264_nvenc and hevc_nvenc too), node 22, python3 with torch, and pip, npm and apt; google-chrome and Playwright browsers draw on the GPU without changing your script; blender downloads itself and uses the GPU. Remotion: add --gl=angle-egl --browser-executable=/usr/bin/google-chrome --concurrency=10. Scripts that render in parallel chunks: 8 to 10 at once for plain pages and CPU work, but at most 4 at once for three.js/WebGL 3D: more overload the GPU and the picture silently freezes for seconds. Files sent once are not sent again while the machine is warm (about 4 minutes after a job), so test a short part first, look at it, then run the full render. It has internet but none of your sign-ins; .env files, keys and .git are never sent. One GPU job runs at a time; stop ends one. If the job says the GPU is not available, run the same command with job on your own computer.",
        json!({
            "operation":{"type":"string","enum":["run","status","stop"]},
            "command":{"type":"string","description":"bash, run on the GPU machine in cwd. Put needed installs first."},
            "files":{"type":"array","items":{"type":"string"},"maxItems":40,"description":"Full paths to send, e.g. /outputs/work/my-video."},
            "outputs":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":20,"description":"Full paths or globs to bring back, e.g. /outputs/work/my-video/out/final.mp4."},
            "cwd":{"type":"string","description":"Default: the first folder in files."},
            "label":{"type":"string","description":"A few words, e.g. Full video render."},
            "minutes":{"type":"integer","minimum":1,"maximum":240,"description":"Time expected, default 60. A command that still writes output after it goes on."},
            "id":{"type":"string"},
            "wait":{"type":"integer","minimum":0,"maximum":600,"description":"With status: seconds to wait for the end; returns the moment it ends. Use 600 when the result is the next thing you need."},
            "sure":{"type":"boolean","description":"With stop: true to end a job that works normally, because its command is wrong or the owner asked. Never because it takes long."}
        }),
        &["operation"],
    )
}

struct Ask {
    command: String,
    files: Vec<String>,
    outputs: Vec<String>,
    cwd: String,
    label: String,
    minutes: u64,
}

fn under(path: &str, roots: &[&str]) -> bool {
    path.len() <= 512 && !path.chars().any(char::is_control) && !path.split('/').any(|p| p == "..") && roots.iter().any(|r| path.strip_prefix(r).is_some_and(|rest| rest.trim_matches('/') != ""))
}

fn ask(v: &Value) -> Result<Ask, String> {
    let list = |key: &str| -> Vec<String> { v[key].as_array().into_iter().flatten().filter_map(|p| p.as_str()).map(|p| p.trim().to_string()).collect() };
    let command = v["command"].as_str().map(str::trim).filter(|c| !c.is_empty()).ok_or("Give the command to run")?;
    if command.len() > 32000 {
        return Err("Command is too long".into());
    }
    let (files, outputs) = (list("files"), list("outputs"));
    if let Some(p) = files.iter().find(|p| !under(p, &["/outputs/", "/workspace/"])) {
        return Err(format!("{p}: files are full paths under /outputs or /workspace, not the whole folder"));
    }
    if outputs.is_empty() {
        return Err("Give outputs: the files or folders under /outputs to bring back".into());
    }
    if let Some(p) = outputs.iter().find(|p| !under(p, &["/outputs/"])) {
        return Err(format!("{p}: outputs are full paths or globs under /outputs"));
    }
    let cwd = match v["cwd"].as_str() {
        Some(c) if c == "/outputs" || under(c, &["/outputs/", "/workspace/"]) => c.to_string(),
        Some(_) => return Err("cwd is a folder under /outputs or /workspace".into()),
        None => "/outputs".into(),
    };
    let label = v["label"].as_str().unwrap_or("Heavy work").split_whitespace().collect::<Vec<_>>().join(" ");
    Ok(Ask {
        command: command.into(),
        cwd: if v["cwd"].is_string() { cwd } else { files.first().cloned().unwrap_or(cwd) },
        files,
        outputs,
        label: label.chars().take(60).collect(),
        minutes: v["minutes"].as_u64().unwrap_or(60).clamp(1, 240),
    })
}

/// Checks a request before the owner's permission is asked.
pub fn check(v: &Value) -> Result<(), String> {
    if !colab::ready() {
        return Err("The GPU is not connected. Use job on your own computer.".into());
    }
    ask(v).map(|_| ())
}

/// Starts the job and returns its id at once.
pub fn start(app: &AppState, bot: &str, v: &Value) -> Result<Value, String> {
    let ask = ask(v)?;
    colab::budget(&app.cfg.data_dir).map_err(|e| format!("{e}. Run the same command with job on your own computer."))?;
    let id = format!("g{}", crate::short_id());
    {
        let mut all = jobs();
        all.retain(|_, j| j.ended.is_none_or(|t| t.elapsed() < Duration::from_secs(24 * 3600)));
        all.insert(
            id.clone(),
            Job { bot: bot.into(), lane: crate::agents::lane(), phase: "Waiting".into(), log: String::new(), exit: None, running: true, stop: false, started: crate::owner_auth::now(), begun: Instant::now(), phase_at: Instant::now(), ended: None },
        );
    }
    let (app, bot, job) = (app.clone(), bot.to_string(), id.clone());
    tokio::spawn(async move {
        let tracked = crate::agents::Tracked::new(&app, &bot, "job", &format!("GPU: {}", ask.label));
        // A panic in the work must still end the job, so it runs as its own task.
        let work = {
            let (app, bot, job) = (app.clone(), bot.clone(), job.clone());
            let step = tracked.handle();
            tokio::spawn(async move { work(&app, &bot, &job, &ask, &step).await })
        };
        let done = work.await.unwrap_or_else(|_| Err("The GPU job broke off inside ZevBot".into()));
        let (exit, log) = match done {
            Ok((exit, log)) => (exit, log),
            Err(e) => (1, e),
        };
        with(&job, |j| {
            j.running = false;
            j.exit = Some(exit);
            j.ended = Some(Instant::now());
            j.phase = "Finished".into();
            j.log = end_of(&log, LOG_BYTES);
        });
        drop(tracked);
    });
    Ok(json!({"id":id,"running":true,"note":"Started on the GPU. Do other work now, or call status with this id and wait 600 when you need the result; you are also told when it finishes. A big project takes a few minutes to pack and send."}))
}

fn end_of(text: &str, max: usize) -> String {
    let mut from = text.len().saturating_sub(max);
    while !text.is_char_boundary(from) {
        from += 1;
    }
    text[from..].to_string()
}

/// The job as the work loop reads host jobs. None: not a GPU job of this start of ZevBot.
pub fn read(id: &str) -> Option<State> {
    with(id, |j| State {
        exit: j.exit,
        log: if j.running { format!("[{}]\n{}", j.phase, j.log) } else { j.log.clone() },
        started: j.started,
        running: j.running,
    })
}

/// A running job, with how long it has really been going: without it a model guesses.
fn running_value(id: &str, j: &Job) -> Value {
    let quiet = if j.log.trim().is_empty() && j.phase == "Running on the GPU" { " The command has printed nothing yet; with `| tail` or a redirect in it, it prints only at its end." } else { "" };
    json!({
        "id": id, "running": true, "phase": j.phase, "phase_for": seconds_text(j.phase_at.elapsed().as_secs()), "job_started": format!("{} ago", seconds_text(j.begun.elapsed().as_secs())), "log": j.log,
        "note": format!("Working normally. A step that fails or hangs ends the job by itself and you are told, so the GPU and its connection need no check and the owner has nothing to do.{quiet} Packing, sending and preparing take a few minutes for a big project, a long render up to an hour. Do other work, or call status with wait 600."),
    })
}

fn status(id: &str) -> Value {
    if let Some(v) = with(id, |j| j.running.then(|| running_value(id, j))).flatten() {
        return v;
    }
    match read(id) {
        Some(s) => crate::hostjobs::status_value(id, Some(&s)),
        None => json!({"id":id,"error":"No such GPU job; it ended with a restart of ZevBot. Start it again."}),
    }
}

/// Waits up to `seconds` for the end of the bot's own job.
pub async fn wait(bot: &str, id: &str, seconds: u64) -> Value {
    if with(id, |j| j.bot != bot).unwrap_or(false) {
        return json!({"id":id,"error":"That job belongs to another bot"});
    }
    let until = Instant::now() + Duration::from_secs(seconds);
    while read(id).is_some_and(|s| s.running) && Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    status(id)
}

/// Ends a job. One that works normally is ended only when the model says it means it (`sure`).
pub fn stop(bot: &str, id: &str, sure: bool) -> Value {
    if !sure && let Some(mut v) = with(id, |j| (j.bot == bot && j.running).then(|| running_value(id, j))).flatten() {
        v["stopping"] = json!(false);
        v["note"] = json!("Not stopped: this job works normally. Stopping throws away what it did, turns the machine off and sends every file again. Waiting is not a reason to stop: call status with wait 600. If the command itself is wrong or the owner wants it ended, call stop again with sure true.");
        return v;
    }
    match with(id, |j| {
        let own = j.bot == bot && j.running;
        j.stop |= own;
        own
    }) {
        Some(true) => json!({"id":id,"stopping":true}),
        _ => json!({"id":id,"error":"No running GPU job of yours has this id"}),
    }
}

/// The owner pressed Stop: the bot's GPU work ends too.
pub fn stop_bot(bot: &str) {
    for j in jobs().values_mut().filter(|j| j.running && j.bot == bot) {
        j.stop = true;
    }
}

/// A stopped sub-agent takes its GPU work with it.
pub fn stop_lane(lane: &str) {
    for j in jobs().values_mut().filter(|j| j.running && j.lane.as_deref() == Some(lane)) {
        j.stop = true;
    }
}

pub fn stop_all() {
    for j in jobs().values_mut().filter(|j| j.running) {
        j.stop = true;
    }
}

fn stopped(id: &str) -> Result<(), String> {
    if with(id, |j| j.stop).unwrap_or(true) { Err("Stopped before it finished.".into()) } else { Ok(()) }
}

/// Adds the machine's time since the last look to the month's use.
async fn count(data: &Path, h: &mut Holder) {
    let on = h.machine.since.elapsed().as_secs();
    if on > h.recorded {
        colab::record(data, &h.machine.gpu, on - h.recorded).await;
        h.recorded = on;
    }
}

async fn turn_off(data: &Path, slot: &mut Option<Holder>) {
    let Some(h) = slot.as_mut() else { return };
    count(data, h).await;
    // Kept on failure, so the next look tries again.
    match colab::delete_runtime(data, &h.machine.name).await {
        Ok(()) => *slot = None,
        Err(e) if !colab::connected(data) => {
            eprintln!("Colab: {e}");
            *slot = None;
        }
        Err(e) => eprintln!("Colab: the GPU machine is still on: {e}"),
    }
}

/// Turns off a machine that has had no work for a while. Called every half minute.
pub async fn reap(data: &Path) {
    let Ok(mut slot) = MACHINE_ON.try_lock() else { return };
    if slot.as_ref().is_some_and(|h| h.used.elapsed() >= IDLE || !colab::ready()) {
        turn_off(data, &mut slot).await;
    } else if let Some(h) = slot.as_mut() {
        count(data, h).await;
    }
}

/// A Python literal for JSON text: a quoted string parsed on the machine.
fn py(v: &Value) -> String {
    format!("json.loads({})", Value::String(v.to_string()))
}

fn seconds_text(s: u64) -> String {
    if s < 90 { format!("{s} s") } else { format!("{} min", s.div_ceil(60)) }
}

type Step = crate::agents::Handle;

fn phase(id: &str, step: &Step, text: &str) {
    with(id, |j| {
        j.phase = text.to_string();
        j.phase_at = Instant::now();
    });
    step.step(text);
}

async fn work(app: &AppState, bot: &str, id: &str, ask: &Ask, step: &Step) -> Result<(i64, String), String> {
    let data = app.cfg.data_dir.clone();
    phase(id, step, "Waiting for the GPU");
    let mut slot = loop {
        stopped(id)?;
        match tokio::time::timeout(Duration::from_secs(1), MACHINE_ON.lock()).await {
            Ok(slot) => break slot,
            Err(_) => continue,
        }
    };
    let done = on_machine(app, &data, bot, id, ask, step, &mut slot).await;
    if let Some(h) = slot.as_mut() {
        h.used = Instant::now();
    }
    // A stop or a machine that no longer answers turns it off at once: nothing is left running there.
    let healthy = match (&done, slot.as_mut()) {
        (Ok(_), _) | (_, None) => true,
        (Err(_), Some(h)) => stopped(id).is_ok() && h.ready && h.machine.ask("_say({'ok':True})", 20).await.is_ok(),
    };
    if !healthy {
        turn_off(&data, &mut slot).await;
    }
    let _ = clean(app, bot).await;
    done
}

async fn on_machine(app: &AppState, data: &Path, bot: &str, id: &str, ask: &Ask, step: &Step, slot: &mut Option<Holder>) -> Result<(i64, String), String> {
    let begun = Instant::now();
    // Another bot's files never share a machine.
    if slot.as_ref().is_some_and(|h| h.bot != bot) {
        turn_off(data, slot).await;
        if slot.is_some() {
            return Err("The GPU machine of the last job could not be turned off. Try again in a few minutes, or use job on your own computer.".into());
        }
    }
    if let Some(h) = slot.as_mut()
        && (h.machine.renew(data).await.is_err() || h.machine.ask("_say({'ok':True})", 20).await.is_err())
    {
        turn_off(data, slot).await;
        *slot = None;
    }
    if slot.is_none() {
        phase(id, step, "Turning on the GPU");
        let machine = match colab::create(data, None).await {
            Ok(m) => m,
            Err(e) => {
                *REFUSED.lock().unwrap() = Some(Instant::now());
                return Err(format!("The GPU is not available now: {e}\nRun the same command now with job on your own computer (slower)."));
            }
        };
        forgive();
        *slot = Some(Holder { machine, bot: bot.into(), used: Instant::now(), recorded: 0, ready: false });
        if let Err(e) = slot.as_mut().unwrap().machine.start_helper(MACHINE).await {
            *REFUSED.lock().unwrap() = Some(Instant::now());
            return Err(format!("{e}\nRun the same command now with job on your own computer (slower)."));
        }
    }
    let h = slot.as_mut().unwrap();
    let m = h.machine.clone();
    if !h.ready {
        m.ask(&format!("zev_launch('setup', json.loads({}), '/root', {{}})", Value::String(Value::String(SETUP.into()).to_string())), 30).await?;
    }
    stopped(id)?;

    // The files: packed in the bot's own computer, sent in pieces side by side.
    phase(id, step, "Packing the files");
    let mut sent = String::from("no files");
    m.ask(&format!("(os.makedirs('/zev/{id}', exist_ok=True), _say({{'ok':True}}))"), 30).await?;
    if !ask.files.is_empty() {
        let have = if h.ready {
            let v = m.ask(&format!("zev_have('{id}')"), 60).await?;
            Some(m.get(v["path"].as_str().unwrap_or(""), 0, v["bytes"].as_u64().unwrap_or(0)).await?)
        } else {
            None
        };
        let packed = pack(app, bot, id, &ask.files, have).await?;
        stopped(id)?;
        let (mb, count) = (packed["bytes"].as_u64().unwrap_or(0) >> 20, packed["sent"].as_u64().unwrap_or(0));
        sent = format!("{count} files, {mb} MB");
        if let Some(skipped) = packed["skipped"].as_array().filter(|s| !s.is_empty()) {
            sent.push_str(&format!(" (kept here: {})", skipped.iter().filter_map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
        }
        let parts = upload(app, bot, id, &m, step).await?;
        phase(id, step, "Unpacking on the GPU");
        if !h.ready {
            setup_done(id, &m, step).await?;
            h.ready = true;
        }
        let gone: Value = serde_json::from_slice(&crate::broker_files::read_named(app, bot, &format!(".gpu/{id}/gone.json"), true)?).unwrap_or(json!([]));
        m.ask(&format!("zev_unpack('{id}', {parts}, {})", py(&gone)), 600).await?;
    } else if !h.ready {
        setup_done(id, &m, step).await?;
        h.ready = true;
    }
    stopped(id)?;

    let prepared = begun.elapsed().as_secs();
    let ran = Instant::now();
    phase(id, step, "Running on the GPU");
    let env = json!({
        "ZEV_GPU": "1", "HOME": "/root", "TZ": crate::env("TZ", "UTC"),
        "PATH": "/opt/zev-runtime/bin:/opt/bin:/usr/local/cuda/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        "PLAYWRIGHT_BROWSERS_PATH": "/opt/zev/browsers", "CHROME": "/usr/bin/google-chrome", "CHROME_PATH": "/usr/bin/google-chrome", "PUPPETEER_EXECUTABLE_PATH": "/usr/bin/google-chrome",
    });
    let cwd = match &ask.cwd {
        c if ask.files.contains(c) => format!("(lambda p: os.path.dirname(p) if os.path.isfile(p) else p)({})", Value::String(c.clone())),
        c => Value::String(c.clone()).to_string(),
    };
    m.ask(&format!("zev_launch('{id}', json.loads({}), {cwd}, {})", Value::String(Value::String(ask.command.clone()).to_string()), py(&env)), 30).await?;
    let (exit, log) = follow(data, id, h, ask, step).await?;
    let ran = ran.elapsed().as_secs();

    // What it made comes back even after a failed command: finished parts can be kept.
    phase(id, step, "Bringing the results back");
    let m = h.machine.clone();
    let mut brought = collect(app, bot, id, &m, ask, step).await;
    if let Err(e) = &brought
        && stopped(id).is_ok()
        && !e.contains("over the limit")
    {
        brought = collect(app, bot, id, &m, ask, step).await;
    }
    count(data, h).await;
    let mut report = format!("{log}\n---\nGPU {}: sent {sent}; ready after {}; the command took {}; units used about {:.2}.\n", h.machine.gpu, seconds_text(prepared), seconds_text(ran), colab::units(&h.machine.gpu, begun.elapsed().as_secs()));
    match brought {
        Ok(text) => {
            report.push_str(&text);
            // A command that ended well but made nothing it promised is not a success.
            let empty = text.starts_with("Brought back: nothing");
            Ok((if exit == 0 && empty { 1 } else { exit }, report))
        }
        Err(e) => {
            report.push_str(&format!("The results did NOT come back: {e}"));
            Ok((if exit == 0 { 1 } else { exit }, report))
        }
    }
}

/// Waits for the machine's own preparation, started when it was turned on.
async fn setup_done(id: &str, m: &Machine, step: &Step) -> Result<(), String> {
    phase(id, step, "Preparing the GPU");
    let started = Instant::now();
    loop {
        stopped(id)?;
        let v = m.ask("zev_state('setup')", 30).await?;
        match v["exit"].as_i64() {
            Some(0) => return Ok(()),
            Some(_) => return Err(format!("The GPU machine could not be prepared: {}\nRun the same command with job on your own computer.", end_of(v["log"].as_str().unwrap_or(""), 600))),
            None if started.elapsed() > Duration::from_secs(360) => return Err("The GPU machine took too long to prepare. Run the same command with job on your own computer.".into()),
            None => tokio::time::sleep(Duration::from_secs(2)).await,
        }
    }
}

/// Follows the command to its end: log, progress, time limit, stop.
async fn follow(data: &Path, id: &str, h: &mut Holder, ask: &Ask, step: &Step) -> Result<(i64, String), String> {
    let started = Instant::now();
    let mut limit = Duration::from_secs(ask.minutes * 60);
    let mut misses = 0;
    let mut counted = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_secs(if started.elapsed().as_secs() < 20 { 1 } else { 4 })).await;
        if let Err(e) = stopped(id) {
            let _ = h.machine.ask(&format!("zev_kill('{id}')"), 20).await;
            return Err(e);
        }
        if counted.elapsed() > Duration::from_secs(60) {
            counted = Instant::now();
            count(data, h).await;
            // An error here shows itself in the next call.
            let _ = h.machine.renew(data).await;
            h.machine.awake().await;
        }
        let v = match h.machine.ask(&format!("zev_state('{id}')"), 30).await {
            Ok(v) => v,
            // A short break in the line, or the machine is gone.
            Err(e) if misses >= 12 => return Err(format!("The GPU machine was lost while working: {e}\nStart it again, or use job on your own computer.")),
            Err(_) => {
                misses += 1;
                if misses % 4 == 0 {
                    let _ = h.machine.start_helper(MACHINE).await;
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
                continue;
            }
        };
        misses = 0;
        let log = v["log"].as_str().unwrap_or("").to_string();
        with(id, |j| j.log = log.clone());
        if let Some((done, total)) = progress(&log) {
            step.progress(done, total, if total == 100 { "%" } else { "" }, started);
        }
        if let Some(exit) = v["exit"].as_i64() {
            return Ok((exit, log));
        }
        if started.elapsed() > limit {
            let idle = h.machine.ask(&format!("zev_idle('{id}')"), 60).await.ok().and_then(|v| v["idle"].as_u64());
            // No answer: looked at again too, since a lost machine shows itself above.
            if started.elapsed() < LONGEST && idle.is_none_or(|s| s < QUIET.as_secs()) {
                limit = started.elapsed() + QUIET;
                continue;
            }
            let _ = h.machine.ask(&format!("zev_kill('{id}')"), 20).await;
            return Ok((124, format!("{log}\nStopped: over its {} minutes and it wrote nothing for a long time.", ask.minutes)));
        }
    }
}

/// The newest "12/340" or "35%" near the end of a log.
fn progress(log: &str) -> Option<(u64, u64)> {
    let tail = end_of(log, 400);
    tail.split(['\n', '\r', ' ', ',', '(', ')', '[', ']', '|']).rev().find_map(|word| {
        if let Some(p) = word.strip_suffix('%') {
            return p.parse::<f64>().ok().filter(|p| (0.0..=100.0).contains(p)).map(|p| (p as u64, 100));
        }
        let (a, b) = word.split_once('/')?;
        let (a, b) = (a.parse::<u64>().ok()?, b.parse::<u64>().ok()?);
        (a <= b && b > 1).then_some((a, b))
    })
}

fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// A script in the bot's own computer, as a background job there, so its shell stays free.
async fn in_computer(app: &AppState, bot: &str, id: &str, command: &str, minutes: u64) -> Result<String, String> {
    let mut name = crate::short_id();
    crate::sandbox::execute(app, bot, &crate::jobs::start_command(&name, command, Some("/outputs")), 30).await?;
    let started = Instant::now();
    let mut restarts = 0;
    loop {
        stopped(id)?;
        tokio::time::sleep(Duration::from_millis(700)).await;
        let out = crate::sandbox::execute(app, bot, &crate::jobs::status_command(&name, 0), 30).await?;
        let s = crate::jobs::status(&name, &out);
        if s["error"].is_string() {
            // The computer turns off when the bot's run ends; the move starts over in a new one.
            if restarts < 3 {
                restarts += 1;
                name = crate::short_id();
                crate::sandbox::execute(app, bot, &crate::jobs::start_command(&name, command, Some("/outputs")), 30).await?;
                continue;
            }
            return Err("Your computer restarted while the files were being moved. Start the GPU job again.".into());
        }
        if s["running"] == false {
            let log = s["log"].as_str().unwrap_or("").trim().to_string();
            return if s["exit"] == 0 { Ok(log) } else { Err(format!("Moving the files failed: {}", end_of(&log, 500))) };
        }
        if started.elapsed() > Duration::from_secs(minutes * 60) {
            return Err("Moving the files took too long".into());
        }
    }
}

async fn clean(app: &AppState, bot: &str) -> Result<(), String> {
    crate::sandbox::execute(app, bot, "rm -rf /outputs/.gpu", 60).await.map(|_| ())
}

async fn pack(app: &AppState, bot: &str, id: &str, files: &[String], have: Option<Vec<u8>>) -> Result<Value, String> {
    let _ = clean(app, bot).await;
    let dir = format!(".gpu/{id}");
    let ask = json!({"files": files, "limit": SEND_LIMIT});
    crate::broker_files::save_scratch(app, bot, &format!("{dir}/ask.json"), ask.to_string().as_bytes())?;
    crate::broker_files::save_scratch(app, bot, &format!("{dir}/pack.py"), PACK.as_bytes())?;
    if let Some(have) = have {
        crate::broker_files::save_scratch(app, bot, &format!("{dir}/have.json"), &have)?;
    }
    let out = in_computer(app, bot, id, &format!("nice -n 10 python3 -I /outputs/{dir}/pack.py /outputs/{dir}"), 20).await?;
    let v: Value = out.lines().last().and_then(|l| serde_json::from_str(l).ok()).ok_or("The files could not be packed")?;
    match v["error"].as_str() {
        Some(e) => Err(e.to_string()),
        None => Ok(v),
    }
}

async fn upload(app: &AppState, bot: &str, id: &str, m: &Machine, step: &Step) -> Result<u64, String> {
    let (file, size) = crate::broker_files::open_named(app, bot, &format!(".gpu/{id}/in.tgz"), true)?;
    let file = Arc::new(file);
    let parts = size.div_ceil(PIECE).max(1);
    phase(id, step, "Sending the files");
    let begun = Instant::now();
    let done = Arc::new(std::sync::atomic::AtomicU64::new(0));
    futures_util::stream::iter((0..parts).map(|i| {
        let (file, done, m) = (file.clone(), done.clone(), m.clone());
        async move {
            stopped(id)?;
            let (from, len) = (i * PIECE, PIECE.min(size - i * PIECE));
            let bytes = tokio::task::spawn_blocking(move || read_at(&file, from, len)).await.map_err(|_| "Cannot read the packed files")??;
            m.put(&format!("/zev/{id}/in.{i}"), &bytes).await?;
            let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            step.progress((n * PIECE) >> 20, (parts * PIECE) >> 20, "MB", begun);
            Ok::<(), String>(())
        }
    }))
    .buffer_unordered(STREAMS)
    .try_collect::<()>()
    .await?;
    Ok(parts)
}

fn read_at(file: &std::fs::File, from: u64, len: u64) -> Result<Vec<u8>, String> {
    use std::os::unix::fs::FileExt;
    let mut buf = vec![0; len as usize];
    file.read_exact_at(&mut buf, from).map_err(|_| "Cannot read the packed files")?;
    Ok(buf)
}

/// Brings the results to the same paths in the bot's computer; returns the list for the model.
async fn collect(app: &AppState, bot: &str, id: &str, m: &Machine, ask: &Ask, step: &Step) -> Result<String, String> {
    let v = m.ask(&format!("zev_collect('{id}', {}, {RESULT_LIMIT})", py(&json!(ask.outputs))), 600).await?;
    let missing = v["missing"].as_array().into_iter().flatten().filter_map(|p| p.as_str()).collect::<Vec<_>>().join(", ");
    let missing = if missing.is_empty() { String::new() } else { format!("\nNothing new was made at: {missing}") };
    let count = v["count"].as_u64().unwrap_or(0);
    if count == 0 {
        return Ok(format!("Brought back: nothing.{missing}"));
    }
    let (path, size) = (v["path"].as_str().unwrap_or("").to_string(), v["bytes"].as_u64().unwrap_or(0));
    let name = format!(".gpu/{id}/out.tar");
    if disk_free(&app.cfg.data_dir).is_some_and(|free| free < 2 * size + (2 << 30)) {
        return Err("the server's disk is too full for them".into());
    }
    crate::broker_files::save_scratch(app, bot, &name, b"")?;
    let parts = size.div_ceil(PIECE).max(1);
    let mut pieces = futures_util::stream::iter((0..parts).map(|i| {
        let (m, path) = (m.clone(), path.clone());
        async move {
            stopped(id)?;
            m.get(&path, i * PIECE, size.min((i + 1) * PIECE)).await
        }
    }))
    .buffered(STREAMS);
    let begun = Instant::now();
    let mut n = 0;
    while let Some(bytes) = pieces.next().await {
        crate::broker_files::append_scratch(app, bot, &name, &bytes?)?;
        n += 1;
        step.progress((n * PIECE) >> 20, (parts * PIECE) >> 20, "MB", begun);
    }
    // Unpacked inside the bot's computer, which can write only its own /outputs.
    in_computer(app, bot, id, &format!("tar -xf {} -C / --no-same-owner --unlink-first", quoted(&format!("/outputs/{name}"))), 20).await?;
    let list = v["files"].as_array().into_iter().flatten().filter_map(|f| Some(format!("{} ({:.1} MB)", f[0].as_str()?, f[1].as_u64()? as f64 / 1048576.0))).collect::<Vec<_>>().join("\n");
    let more = if count > 60 { format!("\nand {} more", count - 60) } else { String::new() };
    Ok(format!("Brought back:\n{list}{more}{missing}"))
}

fn disk_free(path: &Path) -> Option<u64> {
    let out = std::process::Command::new("df").args(["-Pk"]).arg(path).output().ok()?;
    String::from_utf8_lossy(&out.stdout).lines().nth(1)?.split_whitespace().nth(3)?.parse::<u64>().ok().map(|k| k * 1024)
}

// ---------------------------------------------------------------------------------------------
// Renders that were about to use the server's CPUs

pub const USE_GPU: &str = "Refused: heavy renders run on the owner's GPU, not on this server's CPUs. Call gpu run with the same command, files (the project folder) and outputs (the finished files). Only a small still or a test under 3 minutes stays here, in shell with seconds up to 180.";

/// Whether a command is a render that takes minutes on a CPU.
pub fn renders(command: &str) -> bool {
    command.split([';', '&', '|', '\n', '(', ')']).any(|part| {
        let words: Vec<&str> = part.split_whitespace().map(|w| w.trim_matches(['"', '\''])).filter(|w| !(w.contains('=') && !w.starts_with('-') && w.split('=').next().is_some_and(|k| k.chars().all(|c| c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit())))).collect();
        // The program itself, after wrappers such as `nice -n 15` or `timeout 600`.
        let mut words = words.into_iter().skip_while(|w| matches!(*w, "nice" | "nohup" | "time" | "timeout" | "exec" | "env" | "then" | "do" | "sudo" | "ionice") || w.starts_with('-') || w.chars().all(|c| c.is_ascii_digit()));
        let Some(first) = words.next() else { return false };
        let name = |w: &str| w.rsplit('/').next().unwrap_or(w).to_string();
        let script = |w: &str| {
            let n = name(w).to_lowercase();
            n.starts_with("render") && [".sh", ".mjs", ".js", ".cjs", ".ts", ".tsx", ".py"].iter().any(|e| n.ends_with(e))
        };
        let rest: Vec<&str> = words.collect();
        match name(first).as_str() {
            "blender" => rest.iter().any(|w| matches!(*w, "-b" | "--background" | "-a" | "-f")),
            "remotion" => rest.first() == Some(&"render"),
            "npx" | "bunx" | "pnpm" | "yarn" => rest.iter().position(|w| *w == "remotion").is_some_and(|i| rest.get(i + 1) == Some(&"render")),
            "node" | "bash" | "sh" | "python" | "python3" | "bun" | "tsx" | "deno" => rest.iter().find(|w| !w.starts_with('-')).is_some_and(|w| script(w)),
            "ffmpeg" => false,
            _ => script(first),
        }
    })
}

/// Why a render may not start here, if it may not.
pub fn refusal(command: &str, seconds: Option<u64>) -> Option<&'static str> {
    (usable() && seconds.is_none_or(|s| s > 180) && renders(command)).then_some(USE_GPU)
}

/// The bots' standing instruction while the GPU is connected.
pub fn note() -> Option<&'static str> {
    colab::ready().then_some("The owner connected a cloud GPU (Google Colab). Every heavy render or computation (video renders, WebGL or Remotion frames, Blender, AI models, anything over about 2 minutes of CPU) goes through the gpu tool, never through job or shell on this server, unless gpu answers that no GPU is available.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_are_told_from_other_work() {
        for c in [
            "cd /outputs/work/green-dot && P=2 bash render.sh story-full.js 360 out/full final",
            "nice -n 15 node render.mjs --story story.js --from 0 --to 10 --out a.mp4",
            "./render.sh a",
            "npx remotion render src/index.ts Main out.mp4",
            "npx --yes remotion render Main out.mp4",
            "/outputs/work/blender/blender -b scene.blend -a",
            "for s in a b; do nice /outputs/work/blender/blender -b --factory-startup -P props.py -- $s; done",
            "timeout 3000 python3 render.py",
        ] {
            assert!(renders(c), "{c}");
        }
        for c in [
            "cat render.mjs | head -50",
            "grep -n fps render.sh",
            "npm run build",
            "node server.js",
            "ls renders/; ffprobe out.mp4",
            "ffmpeg -i a.mp4 -vf scale=640:-2 b.mp4",
            "npx remotion still src/index.ts Main out.png",
            "node --check render.mjs.bak",
            "cp render.sh /tmp/",
        ] {
            assert!(!renders(c), "{c}");
        }
    }

    #[test]
    fn requests_stay_inside_the_bots_folders() {
        let base = json!({"operation":"run","command":"bash render.sh","files":["/outputs/work/a"],"outputs":["/outputs/work/a/out/*.mp4"]});
        let a = ask(&base).unwrap();
        assert_eq!((a.cwd.as_str(), a.minutes), ("/outputs/work/a", 60));
        for (key, bad) in [
            ("files", json!(["/etc/passwd"])),
            ("files", json!(["/outputs"])),
            ("files", json!(["/outputs/"])),
            ("files", json!(["/outputs/../etc"])),
            ("files", json!(["work/a"])),
            ("outputs", json!(["/workspace/a"])),
            ("outputs", json!([])),
            ("outputs", json!(["/outputs/a/../../x"])),
            ("cwd", json!("/root")),
            ("command", json!(" ")),
        ] {
            let mut v = base.clone();
            v[key] = bad.clone();
            assert!(ask(&v).is_err(), "{key} {bad}");
        }
    }

    #[test]
    fn progress_is_read_from_the_log_end() {
        assert_eq!(progress("frame 12/340\n"), Some((12, 340)));
        assert_eq!(progress("a 1/9\nRendered 35.5% of it"), Some((35, 100)));
        assert_eq!(progress("wrote /outputs/work/a.mp4"), None);
        assert_eq!(progress("fps 30/1"), None);
        assert_eq!(progress(""), None);
    }

    #[test]
    fn ids_and_log_ends() {
        assert!(is_gpu("g12ab") && !is_gpu("h12ab") && !is_gpu("12ab") && !is_gpu("g/../x"));
        assert_eq!(end_of("aé", 1), "");
        assert_eq!(end_of("abc", 2), "bc");
        assert_eq!(status("gnone")["error"].is_string(), true);
    }

    /// 1 Jan 2027: a healthy render was stopped after 8 minutes and the owner was told it hung for
    /// six hours. Status now carries the real time, and a stop needs a reason.
    #[test]
    fn a_healthy_job_says_how_long_it_runs_and_is_not_stopped_lightly() {
        let (id, now) = (format!("g{}", crate::short_id()), Instant::now());
        jobs().insert(id.clone(), Job { bot: "b".into(), lane: None, phase: "Running on the GPU".into(), log: String::new(), exit: None, running: true, stop: false, started: 1, begun: now, phase_at: now, ended: None });
        let v = status(&id);
        assert_eq!((v["running"].as_bool(), v["job_started"].as_str()), (Some(true), Some("0 s ago")));
        assert!(v["note"].as_str().unwrap().contains("printed nothing yet"));
        assert_eq!(stop("b", &id, false)["stopping"], false);
        assert!(stopped(&id).is_ok());
        assert!(stop("other", &id, true)["error"].is_string());
        assert_eq!(stop("b", &id, true)["stopping"], true);
        assert!(stopped(&id).is_err());
        jobs().remove(&id);
    }

    /// The packer, run as it runs in the bot's computer.
    #[test]
    fn packing_follows_links_and_leaves_secrets() {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("zev-gpu-{}", crate::short_id()));
        let (out, d) = (dir.join("outputs"), dir.join("job"));
        for p in ["a/clips", "kit/node_modules/x", "a/.git", "a/empty"] {
            std::fs::create_dir_all(out.join(p)).unwrap();
        }
        std::fs::create_dir_all(&d).unwrap();
        for (p, t) in [("a/render.mjs", "code"), ("a/.env", "SECRET=1"), ("a/.git/config", "x"), ("a/clips/1.txt", "one"), ("kit/node_modules/x/i.js", "lib"), ("kit/other.txt", "not needed"), ("secret.pem", "k")] {
            std::fs::write(out.join(p), t).unwrap();
        }
        let link = |to: &str, at: &str| std::os::unix::fs::symlink(to, out.join(at)).unwrap();
        link(out.join("kit/node_modules").to_str().unwrap(), "a/node_modules");
        link("/etc/hosts", "a/hosts");
        link("../a", "a/clips/loop");
        std::fs::write(d.join("pack.py"), PACK).unwrap();
        let run = |ask: Value| -> Value {
            std::fs::write(d.join("ask.json"), ask.to_string()).unwrap();
            let o = std::process::Command::new("python3").arg("-I").arg(d.join("pack.py")).arg(&d).output().unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            serde_json::from_slice(&o.stdout).unwrap()
        };
        let names = || -> Vec<String> {
            let o = std::process::Command::new("tar").arg("-tzf").arg(d.join("in.tgz")).output().unwrap();
            let base = out.to_str().unwrap().trim_start_matches('/').to_string();
            let mut v: Vec<String> = String::from_utf8_lossy(&o.stdout).lines().map(|l| l.trim_start_matches('/').trim_start_matches(&base).trim_end_matches('/').to_string()).collect();
            v.sort();
            v
        };
        let roots = json!([out.to_str().unwrap()]);
        let a = out.join("a");
        let v = run(json!({"files":[a],"limit":1000000,"roots":roots}));
        assert!(v["error"].is_null(), "{v}");
        assert_eq!(names(), ["/a/clips/1.txt", "/a/clips/loop", "/a/empty", "/a/hosts", "/a/node_modules", "/a/render.mjs", "/kit/node_modules/x/i.js"]);
        assert_eq!(v["skipped"].as_array().unwrap().len(), 2, "{v}");

        // The machine already has one file, holds one that is gone here, and one of another folder.
        use std::os::unix::fs::MetadataExt;
        let clip = a.join("clips/1.txt");
        let m = std::fs::metadata(&clip).unwrap();
        let have = json!({clip.to_str().unwrap(): [m.size(), m.mtime()], a.join("old.mp4").to_str().unwrap(): [3, 3], out.join("b/x").to_str().unwrap(): [3, 3]});
        std::fs::write(d.join("have.json"), have.to_string()).unwrap();
        run(json!({"files":[a],"limit":1000000,"roots":roots}));
        assert!(!names().contains(&"/a/clips/1.txt".to_string()));
        let gone: Value = serde_json::from_slice(&std::fs::read(d.join("gone.json")).unwrap()).unwrap();
        assert_eq!(gone, json!([a.join("old.mp4")]));

        assert!(run(json!({"files":[a],"limit":3,"roots":roots}))["error"].as_str().unwrap().contains("too much"));
        assert!(run(json!({"files":[out.join("nope")],"limit":3,"roots":roots}))["error"].as_str().unwrap().contains("not found"));
        assert!(run(json!({"files":["/etc/hosts"],"limit":3,"roots":roots}))["error"].is_string());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A whole job on a real machine, from a real bot computer (Linux only): a render with the
    /// GPU's Chrome and encoder, a second run on the warm machine, and a failed command.
    /// ZEV_GPU_LIVE names a file with the machine's address and token.
    #[tokio::test]
    #[ignore]
    async fn a_real_job_goes_and_comes_back() {
        let live = std::fs::read_to_string(std::env::var("ZEV_GPU_LIVE").unwrap()).unwrap();
        let mut words = live.split_whitespace();
        let mut machine = Machine::at(words.next().unwrap(), words.next().unwrap());
        machine.new_kernel().await.unwrap();
        machine.start_helper(MACHINE).await.unwrap();
        assert!(machine.ask("nope()", 20).await.unwrap_err().contains("NameError"));
        let dir = std::env::temp_dir().join(format!("zev-gpu-live-{}", crate::short_id()));
        let cfg = crate::runner::Config {
            data_dir: dir.join("private"),
            workspace: dir.join("work"),
            user_name: "Owner".into(),
            bin_dir: std::env::var("ZEV_BIN_DIR").unwrap().into(),
            api_url: "http://localhost".into(),
            bot_token: "test-token".into(),
            run_timeout: Duration::from_secs(60),
            default_harness: "pi".into(),
        };
        let work_dir = cfg.data_dir.join("outputs/b1/work/demo");
        std::fs::create_dir_all(work_dir.join("assets")).unwrap();
        std::fs::create_dir_all(&cfg.workspace).unwrap();
        std::fs::write(cfg.data_dir.join("egress.sock"), "").unwrap();
        std::fs::write(work_dir.join("assets/big.bin"), crate::random_bytes(30 << 20)).unwrap();
        std::fs::write(work_dir.join(".env"), "SECRET=1").unwrap();
        std::fs::write(work_dir.join("page.html"), "<body style='margin:0;background:#123'><script>const g=document.createElement('canvas').getContext('webgl2');document.title=g.getParameter(g.getExtension('WEBGL_debug_renderer_info').UNMASKED_RENDERER_WEBGL);document.body.innerHTML='<h1 style=color:#fff>'+document.title+'</h1>'</script>").unwrap();
        std::fs::write(work_dir.join("render.sh"), "set -e\nmkdir -p out; test ! -e .env\ngoogle-chrome --headless --use-angle=swiftshader --screenshot=$PWD/out/shot.png --window-size=1280,720 file://$PWD/page.html 2>/dev/null\ngoogle-chrome --headless --dump-dom file://$PWD/page.html 2>/dev/null | grep -o 'NVIDIA L4'\nffmpeg -v error -y -loop 1 -t 4 -r 30 -i out/shot.png -vf format=yuv420p -c:v h264_nvenc out/a.mp4\nsha256sum assets/big.bin > out/sum.txt\nfor i in 1 2 3; do echo \"$i/3\"; sleep 1; done\n").unwrap();
        let db = crate::db::Db::open(Path::new(":memory:")).unwrap();
        let app = crate::runner::App::new(db, cfg, None);
        *MACHINE_ON.lock().await = Some(Holder { machine, bot: "b1".into(), used: Instant::now(), recorded: 0, ready: false });
        colab::set_ready(true);
        let run = |command: &str| json!({"operation":"run","command":command,"files":["/outputs/work/demo"],"outputs":["/outputs/work/demo/out"],"minutes":2});
        for round in 0..2 {
            let id = start(&app, "b1", &run("bash render.sh")).unwrap()["id"].as_str().unwrap().to_string();
            let done = wait("b1", &id, 240).await;
            println!("round {round}: {}", done["log"].as_str().unwrap_or(""));
            assert_eq!(done["exit"], 0, "{done}");
            assert!(done["log"].as_str().unwrap().contains("NVIDIA L4"));
            assert!(work_dir.join("out/a.mp4").metadata().unwrap().len() > 1000);
            let sum = std::process::Command::new("sha256sum").arg(work_dir.join("assets/big.bin")).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&sum.stdout)[..64], std::fs::read_to_string(work_dir.join("out/sum.txt")).unwrap()[..64]);
        }
        let id = start(&app, "b1", &run("echo oops; exit 3")).unwrap()["id"].as_str().unwrap().to_string();
        assert_eq!(wait("other", &id, 0).await["error"].is_string(), true);
        let done = wait("b1", &id, 120).await;
        println!("{done}");
        assert_eq!(done["exit"], 3);
        assert!(!cfg_dir(&app).join("outputs/b1/.gpu").exists());
        crate::sandbox::stop(&app, "b1").await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    #[ignore]
    async fn many_calls_all_answer() {
        let live = std::fs::read_to_string(std::env::var("ZEV_GPU_LIVE").unwrap()).unwrap();
        let mut words = live.split_whitespace();
        let mut m = Machine::at(words.next().unwrap(), words.next().unwrap());
        m.new_kernel().await.unwrap();
        m.start_helper(MACHINE).await.unwrap();
        for i in 0..25 {
            let t = Instant::now();
            let r = m.ask(&format!("_say({{'i':{i}}})"), 8).await;
            println!("{i} {:?} {:?}", r.map(|v| v["i"].as_i64()), t.elapsed());
        }
    }

    /// Any job on any project: ZEV_GPU_DATA is a data folder that holds outputs/b1, and
    /// ZEV_GPU_ASK the arguments of `gpu run`.
    #[tokio::test]
    #[ignore]
    async fn a_real_project() {
        let live = std::fs::read_to_string(std::env::var("ZEV_GPU_LIVE").unwrap()).unwrap();
        let mut words = live.split_whitespace();
        let mut machine = Machine::at(words.next().unwrap(), words.next().unwrap());
        machine.new_kernel().await.unwrap();
        machine.start_helper(MACHINE).await.unwrap();
        let data = std::path::PathBuf::from(std::env::var("ZEV_GPU_DATA").unwrap());
        let cfg = crate::runner::Config {
            workspace: data.join("work"),
            data_dir: data,
            user_name: "Owner".into(),
            bin_dir: std::env::var("ZEV_BIN_DIR").unwrap().into(),
            api_url: "http://localhost".into(),
            bot_token: "test-token".into(),
            run_timeout: Duration::from_secs(60),
            default_harness: "pi".into(),
        };
        std::fs::create_dir_all(&cfg.workspace).unwrap();
        std::fs::write(cfg.data_dir.join("egress.sock"), "").unwrap();
        let app = crate::runner::App::new(crate::db::Db::open(Path::new(":memory:")).unwrap(), cfg, None);
        *MACHINE_ON.lock().await = Some(Holder { machine, bot: "b1".into(), used: Instant::now(), recorded: 0, ready: false });
        colab::set_ready(true);
        let ask: Value = serde_json::from_str(&std::env::var("ZEV_GPU_ASK").unwrap()).unwrap();
        let id = start(&app, "b1", &ask).unwrap()["id"].as_str().unwrap().to_string();
        let (t, mut last) = (Instant::now(), String::new());
        while read(&id).is_some_and(|s| s.running) {
            let now = with(&id, |j| j.phase.clone()).unwrap_or_default();
            if now != last {
                println!("{:>4}s {now}", t.elapsed().as_secs());
                last = now;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let done = wait("b1", &id, 0).await;
        println!("{:>4}s exit {}\n{}", t.elapsed().as_secs(), done["exit"], done["log"].as_str().unwrap_or(""));
        crate::sandbox::stop(&app, "b1").await;
        assert_eq!(done["exit"], 0);
    }

    fn cfg_dir(app: &AppState) -> std::path::PathBuf {
        app.cfg.data_dir.clone()
    }
}
