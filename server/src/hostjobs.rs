//! Background jobs on the host server (through zev-rootd): a deploy or another long
//! owner-approved host command runs detached while the run keeps working and the owner's
//! "kitna rahta?" is answered from its real progress. Each job lives in
//! /var/lib/zev-hostjobs/<id> (cmd, log, started, exit), group-readable by ZevBot's user so botd
//! reads progress straight from the files with no extra root call. Ids start with "h" (other
//! job ids are hex), so `job status` knows where to look.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::io::{Read, Seek, SeekFrom};

pub const ROOT: &str = "/var/lib/zev-hostjobs";
const TAIL_BYTES: u64 = 6000;
/// Days a finished job's folder is kept.
const KEEP_DAYS: u32 = 7;

/// Host commands that take minutes: they always run as a background job.
pub fn long(command: &str) -> bool {
    let c = command.to_lowercase();
    let deploy = crate::server_guard::deploy_command();
    [deploy, "npm ci", "npm install", "npm run build", "next build", "docker build", "cargo build", "apt-get upgrade", "apt upgrade"]
        .iter()
        .any(|k| c.contains(k))
        && !c.contains("--help")
}

/// Whether a host command deploys a website (its progress gets phases and an estimate).
pub fn deploys(command: &str) -> bool {
    command.contains(crate::server_guard::deploy_command()) && !command.contains("--build-only")
}

pub fn new_id() -> String {
    format!("h{}", crate::short_id())
}

pub fn is_host(id: &str) -> bool {
    id.starts_with('h') && crate::jobs::valid_id(id)
}

/// The group id of this process: the job's files are made readable to it.
fn own_gid() -> Option<u32> {
    std::fs::read_to_string("/proc/self/status").ok()?.lines().find_map(|l| l.strip_prefix("Gid:")?.split_whitespace().next()?.parse().ok())
}

/// The root script that starts `command` detached and returns at once with "started".
pub fn start_script(id: &str, command: &str) -> String {
    let gid = own_gid().map(|g| g.to_string()).unwrap_or_else(|| "root".into());
    format!(
        r#"# zev host job {id}: {shown}
set -e
umask 027
mkdir -p -m 750 {ROOT}
chgrp {gid} {ROOT}
find {ROOT} -mindepth 1 -maxdepth 1 -type d -mtime +{KEEP_DAYS} -exec rm -rf {{}} + 2>/dev/null || true
d={ROOT}/{id}
mkdir -m 750 "$d"
printf %s {b64} | base64 -d > "$d/cmd"
: > "$d/log"
date +%s > "$d/started"
chgrp -R {gid} "$d"
cd /
setsid nohup bash -c 'bash "$1/cmd" >> "$1/log" 2>&1; echo $? > "$1/exit.tmp"; chgrp {gid} "$1/exit.tmp"; mv "$1/exit.tmp" "$1/exit"' _ "$d" > /dev/null 2>&1 < /dev/null &
echo started"#,
        b64 = STANDARD.encode(command),
        // For the audit log only: one line, so nothing after it can run.
        shown = command.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect::<String>(),
    )
}

#[derive(Debug, Clone, PartialEq)]
pub struct State {
    pub exit: Option<i64>,
    pub log: String,
    /// Unix time the job started.
    pub started: u64,
    pub running: bool,
}

fn tail(path: &str, bytes: u64) -> String {
    let Ok(mut file) = std::fs::File::open(path) else { return String::new() };
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = file.seek(SeekFrom::Start(size.saturating_sub(bytes)));
    let mut buf = Vec::new();
    let _ = file.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

/// The job's state read from its folder; None when it does not exist or cannot be read.
pub fn read_in(root: &str, id: &str) -> Option<State> {
    if !is_host(id) {
        return None;
    }
    let dir = format!("{root}/{id}");
    let started = std::fs::read_to_string(format!("{dir}/started")).ok()?.trim().parse().ok()?;
    let exit = std::fs::read_to_string(format!("{dir}/exit")).ok().map(|s| s.trim().parse::<i64>().ok());
    Some(State { running: exit.is_none(), exit: exit.flatten(), log: tail(&format!("{dir}/log"), TAIL_BYTES), started })
}

pub fn read(id: &str) -> Option<State> {
    read_in(ROOT, id)
}

/// The job status reply for the model, in the same shape as a sandbox job's.
pub fn status_value(id: &str, state: Option<&State>) -> Value {
    match state {
        None => json!({"id":id,"error":"No such host job"}),
        Some(s) if s.running => json!({"id":id,"running":true,"log":s.log}),
        Some(s) => json!({"id":id,"running":false,"exit":s.exit,"passed":s.exit==Some(0),"log":s.log}),
    }
}

/// Waits up to `seconds` for the job to end, checking its files every two seconds.
pub async fn wait(id: &str, seconds: u64) -> Value {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    loop {
        let state = read(id);
        if state.as_ref().is_none_or(|s| !s.running) || std::time::Instant::now() >= until {
            return status_value(id, state.as_ref());
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
}

/// The latest step a deploy log reports: the deploy command's own lines
/// "[site-deploy <date> <time>] <step> (+Ns, total Ns)" and the receiver's
/// "[bluegreen HH:MM:SS] <step>". Returns the step and, for deploy command lines, the seconds
/// since the job started when that step began.
pub fn phase(log: &str) -> Option<(String, Option<u64>)> {
    let own = format!("[{} ", crate::server_guard::deploy_command());
    log.lines().rev().find_map(|line| {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix(own.as_str()) {
            let (_, text) = rest.split_once("] ")?;
            let (step, total) = match text.rsplit_once(" (+") {
                Some((step, timing)) => (step, timing.split("total ").nth(1).and_then(|t| t.trim_end_matches(')').trim_end_matches('s').parse().ok())),
                None => (text, None),
            };
            return Some((step.trim().to_string(), total));
        }
        let rest = line.strip_prefix("[bluegreen ")?;
        let (_, text) = rest.split_once("] ")?;
        Some((text.trim().to_string(), None))
    })
}

/// Seconds a step of a warm (cached) web app deploy usually takes, in order. A step not listed counts as part of the receiver's release.
const DEPLOY_STEPS: &[(&str, u64)] = &[
    ("free disk", 2),
    ("fetching", 3),
    ("target revision", 3),
    ("dependency key", 30),
    ("npm ci", 70),
    ("typecheck api", 40),
    ("build dashboard", 150),
    ("build marketing", 40),
    ("build storefront", 40),
    ("production install", 45),
    ("delivery tests", 5),
    ("packaging", 60),
    ("artifact", 2),
    ("handing release", 240),
];

/// Seconds a deploy has left, from its current step and how long it has been in it.
pub fn deploy_left(step: &str, step_began: Option<u64>, elapsed: u64) -> u64 {
    let step = step.to_lowercase();
    let at = DEPLOY_STEPS
        .iter()
        .position(|(name, _)| step.starts_with(name))
        .unwrap_or(DEPLOY_STEPS.len() - 1);
    let in_step = step_began.map_or(0, |b| elapsed.saturating_sub(b));
    let current = DEPLOY_STEPS[at].1.saturating_sub(in_step).max(15);
    let after: u64 = DEPLOY_STEPS[at + 1..].iter().map(|(_, s)| s).sum();
    current + after
}

/// What a running host job is doing, for the owner's status question.
#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    pub label: String,
    pub deploy: bool,
    pub step: Option<String>,
    pub elapsed: u64,
    /// Seconds left, for a deploy.
    pub left: Option<u64>,
}

pub fn progress(label: &str, command: &str, state: &State, now: u64) -> Progress {
    let elapsed = now.saturating_sub(state.started);
    let deploy = deploys(command);
    let found = phase(&state.log);
    let left = deploy.then(|| match &found {
        Some((step, began)) => deploy_left(step, *began, elapsed),
        None => deploy_left("free disk", None, elapsed),
    });
    Progress { label: label.to_string(), deploy, step: found.map(|(s, _)| s), elapsed, left }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Host jobs a bot's run started and has not seen finish: (bot, id, label, command).
static RUNNING: std::sync::Mutex<Vec<(String, String, String, String)>> = std::sync::Mutex::new(Vec::new());

pub fn register(bot: &str, id: &str, label: &str, command: &str) {
    RUNNING.lock().unwrap().push((bot.into(), id.into(), label.into(), command.into()));
}

pub fn forget(bot: &str, id: &str) {
    RUNNING.lock().unwrap().retain(|(b, j, _, _)| !(b == bot && j == id));
}

/// A new run starts with no host jobs of an earlier run in its status.
pub fn forget_bot(bot: &str) {
    RUNNING.lock().unwrap().retain(|(b, ..)| b != bot);
}

/// Bots that have host jobs registered.
pub fn bots_running() -> Vec<String> {
    let mut bots: Vec<String> = RUNNING.lock().unwrap().iter().map(|(b, ..)| b.clone()).collect();
    bots.sort();
    bots.dedup();
    bots
}

/// Live progress of the bot's running host jobs, read from their files.
pub fn running(bot: &str) -> Vec<Progress> {
    let jobs: Vec<_> = RUNNING.lock().unwrap().iter().filter(|(b, ..)| b == bot).cloned().collect();
    let now = now();
    jobs.into_iter()
        .filter_map(|(_, id, label, command)| {
            let state = read(&id)?;
            state.running.then(|| progress(&label, &command, &state, now))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "[site-deploy 2026-11-24 12:16:17] free disk: 29G (+0s, total 0s)\n[site-deploy 2026-11-24 12:16:21] npm ci skipped: node_modules restored from cache (+3s, total 4s)\n[site-deploy 2026-11-24 12:16:40] typecheck api (+19s, total 23s)\n[site-deploy 2026-11-24 12:17:03] build dashboard (+23s, total 46s)\n   Creating an optimized production build ...\n";

    #[test]
    fn long_host_commands_go_to_the_background_and_deploys_get_phases() {
        assert!(long("sudo /usr/local/sbin/site-deploy") && long("cd /srv/app && npm ci"));
        assert!(!long("sudo site-switch status") && !long("curl -s https://app.acme.example/api/health"));
        assert!(deploys("sudo site-deploy") && !deploys("sudo site-deploy --build-only"));
        assert!(is_host("h1a2b3c4d") && !is_host("1a2b3c4d") && !is_host("h../x"));
        assert_eq!(phase(LOG), Some(("build dashboard".into(), Some(46))));
        assert_eq!(phase("[bluegreen 12:30:01] Draining green for 90s before stopping it\n"), Some(("Draining green for 90s before stopping it".into(), None)));
        assert_eq!(phase("no markers\n"), None);
        let early = deploy_left("free disk: 29G", Some(0), 0);
        let building = deploy_left("build dashboard", Some(46), 106);
        let releasing = deploy_left("Draining green for 90s", None, 600);
        assert!(early > building && building > releasing, "{early} {building} {releasing}");
        assert_eq!(building, 90 + 40 + 40 + 45 + 5 + 60 + 2 + 240);
        assert_eq!(deploy_left("build dashboard", Some(0), 1000), 15 + 40 + 40 + 45 + 5 + 60 + 2 + 240, "an overrun step still has a little left");
    }

    #[test]
    fn a_host_job_runs_detached_and_its_files_give_state_and_progress() {
        let root = format!("/tmp/zev-hostjobs-test-{}", crate::short_id());
        let id = new_id();
        // The real script runs as root under zev-rootd; here the same script runs with ROOT
        // pointed at a scratch folder (chgrp to our own group works without root).
        let script = start_script(&id, "echo '[site-deploy 2026-11-24 12:00:00] npm ci (+0s, total 0s)'; sleep 1; echo done; exit 3").replace(ROOT, &root);
        let out = std::process::Command::new("bash").args(["-c", &script]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "started", "{}", String::from_utf8_lossy(&out.stderr));
        let first = read_in(&root, &id).unwrap();
        assert!(first.running);
        let p = progress("deploy", "sudo site-deploy", &first, first.started + 5);
        assert!(p.deploy && p.left.unwrap() > 600, "{p:?}");
        std::thread::sleep(std::time::Duration::from_millis(1600));
        let done = read_in(&root, &id).unwrap();
        assert_eq!((done.running, done.exit), (false, Some(3)));
        assert!(done.log.contains("done"));
        assert_eq!(status_value(&id, Some(&done))["passed"], false);
        assert!(read_in(&root, "hmissing1").is_none());
        std::fs::remove_dir_all(root).unwrap();
    }
}
