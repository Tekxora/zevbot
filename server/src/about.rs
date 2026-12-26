//! What the profile menu knows about ZevBot itself: its version, an update the owner can install
//! with one click, and when to ask for a star on GitHub (ADR 0060).
//!
//! The only outside address is GitHub's list of releases, and the question carries nothing about
//! this installation. An update is built beside the running version; nothing is replaced before it
//! is built and answers with the right version number.
use crate::{AppState, Res, bad, env, owner_request, screen};
use axum::{Json, extract::State, http::HeaderMap};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::{Output, Stdio},
    sync::Mutex,
    time::Duration,
};
use tokio::process::Command;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// What an update replaces, beside `botd` itself. `zev-rootd` belongs to root and stays.
const PROGRAMS: [&str; 4] = ["botctl", "zev-egress", "zev-mcp", "botd"];
const LATEST: &str = "latest_release";
const STAR: &str = "star_prompt";
const DAY: i64 = 24 * 3600 * 1000;
const CHECK_EVERY: Duration = Duration::from_secs(12 * 3600);
/// How long an update that is ready waits for bots to finish their work.
const WAIT_FOR_BOTS: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
struct Release {
    version: String,
    name: String,
    notes: String,
    url: String,
}

#[derive(Clone, Default, Serialize)]
struct Progress {
    /// "", "working", "restarting" or "failed".
    state: &'static str,
    text: String,
}
static PROGRESS: Mutex<Option<Progress>> = Mutex::new(None);

fn progress() -> Progress {
    PROGRESS.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}
fn report(state: &'static str, text: &str) {
    println!("Update: {text}");
    *PROGRESS.lock().unwrap_or_else(|e| e.into_inner()) = Some(Progress { state, text: text.into() });
}

/// `owner/name` on GitHub. Empty: no update check and no star.
fn repository() -> Option<String> {
    let set = env("ZEV_REPOSITORY", env!("CARGO_PKG_REPOSITORY"));
    let name = set.trim().trim_start_matches("https://github.com/").trim_end_matches('/').trim_end_matches(".git");
    let part = |s: &str| !s.is_empty() && !s.starts_with(['.', '-']) && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    name.split_once('/').filter(|(owner, repo)| part(owner) && part(repo)).map(|_| name.to_string())
}

fn numbers(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.strip_prefix('v').unwrap_or(version).split('.');
    let mut next = || parts.next().filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))?.parse().ok();
    let all = [next()?, next()?, next()?];
    parts.next().is_none().then_some(all)
}
fn newer(version: &str) -> bool {
    numbers(version) > numbers(VERSION)
}

fn release(v: &Value, repository: &str) -> Option<Release> {
    let tag = v["tag_name"].as_str().filter(|t| numbers(t).is_some())?;
    if v["draft"] == true || v["prerelease"] == true {
        return None;
    }
    let text = |key: &str, most: usize| v[key].as_str().unwrap_or("").chars().take(most).collect::<String>();
    Some(Release {
        version: tag.trim_start_matches('v').into(),
        name: text("name", 200),
        notes: text("body", 20_000),
        url: format!("https://github.com/{repository}/releases/tag/{tag}"),
    })
}

async fn check(app: &AppState) -> Result<(), String> {
    let repository = repository().ok_or("This copy of ZevBot does not say where its updates are")?;
    let client = reqwest::Client::builder().timeout(Duration::from_secs(20)).build().map_err(|_| "Cannot reach GitHub")?;
    let answer = client
        .get(format!("https://api.github.com/repos/{repository}/releases/latest"))
        .header("User-Agent", "ZevBot")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|_| "Cannot reach GitHub")?;
    if answer.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(()); // nothing released yet
    }
    if !answer.status().is_success() {
        return Err(format!("GitHub answered {}. Try again later.", answer.status().as_u16()));
    }
    let v: Value = answer.json().await.map_err(|_| "GitHub's answer was not understood")?;
    if let Some(found) = release(&v, &repository) {
        let _ = app.db.set_permission(LATEST, &serde_json::to_string(&found).unwrap_or_default());
    }
    Ok(())
}

fn latest(app: &AppState) -> Option<Release> {
    serde_json::from_str::<Release>(&app.db.permission(LATEST, "")).ok().filter(|r| newer(&r.version))
}

pub fn start(app: AppState) {
    if env("ZEV_UPDATE_CHECK", "on") == "off" || repository().is_none() {
        return;
    }
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(30)).await;
        loop {
            if let Err(e) = check(&app).await {
                eprintln!("Update check: {e}");
            }
            tokio::time::sleep(CHECK_EVERY).await;
        }
    });
}

// ---- A star on GitHub ----

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Star {
    /// The owner opened GitHub or does not want to be asked.
    settled: bool,
    /// How often the window was shown.
    asked: u32,
    /// Not before this time, in milliseconds.
    after: i64,
}

impl Star {
    fn shown(&mut self, now: i64) {
        self.asked += 1;
        self.after = now + 14 * DAY;
    }
}

/// Asked once ZevBot has proved useful: days of use, bots of the owner's own, and work they did.
fn star_due(s: &Star, now: i64, first_day: i64, own_bots: usize, answers: i64) -> bool {
    !s.settled && s.asked < 2 && now >= s.after && now - first_day >= 3 * DAY && own_bots >= 2 && answers >= 20
}

fn ask_for_star(app: &AppState) -> bool {
    let star: Star = serde_json::from_str(&app.db.permission(STAR, "{}")).unwrap_or_default();
    let bots = app.db.bots();
    let first = bots.iter().map(|b| b.created_at).min().unwrap_or(i64::MAX);
    let own = bots.iter().filter(|b| !b.primary).count();
    let answers = app.db.conn().query_row("SELECT count(*) FROM messages WHERE role = 'bot' AND error = 0", [], |r| r.get(0)).unwrap_or(0);
    star_due(&star, chrono::Utc::now().timestamp_millis(), first, own, answers)
}

pub async fn star(State(app): State<AppState>, headers: HeaderMap, Json(v): Json<Value>) -> Res {
    owner_request(&headers)?;
    let mut star: Star = serde_json::from_str(&app.db.permission(STAR, "{}")).unwrap_or_default();
    match v["answer"].as_str() {
        Some("opened" | "never") => star.settled = true,
        // Counted before the window opens: closing the page instead of answering is no third time.
        Some("shown") if ask_for_star(&app) => star.shown(chrono::Utc::now().timestamp_millis()),
        Some("later") => {}
        _ => return Err(bad("Unknown answer")),
    }
    app.db.set_permission(STAR, &serde_json::to_string(&star).unwrap_or_default()).map_err(|_| bad("Could not save the answer"))?;
    Ok(Json(json!({"ok":true})))
}

// ---- The menu ----

pub async fn get(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let repository = repository();
    let latest = latest(&app);
    let blocked = match &latest {
        Some(_) => place().err(),
        None => None,
    };
    Ok(Json(json!({
        "version": VERSION,
        "repository": repository.as_ref().map(|r| format!("https://github.com/{r}")),
        "update": latest,
        // Why the button cannot do it here; the owner then updates by hand.
        "byHand": blocked,
        "progress": progress(),
        "askForStar": repository.is_some() && ask_for_star(&app),
        "products": env("ZEV_SHOW_PRODUCTS", "on") != "off",
    })))
}

pub async fn check_now(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    check(&app).await.map_err(bad)?;
    get(State(app), headers).await
}

// ---- Installing ----

struct Place {
    /// The Git copy ZevBot was built from.
    source: PathBuf,
    /// Where the running programs are.
    programs: PathBuf,
    cargo: PathBuf,
}

fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".zev-write-{}", crate::short_id()));
    std::fs::write(&probe, b"").is_ok() && std::fs::remove_file(&probe).is_ok()
}

/// Whether this server can update itself, and where everything is.
fn place() -> Result<Place, String> {
    let programs = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)).ok_or("The program's folder is unknown.")?;
    let source = match std::env::var_os("ZEV_SOURCE_DIR").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => programs.ancestors().find(|d| d.join(".git").exists() && d.join("server/Cargo.toml").exists()).map(PathBuf::from).ok_or("The folder with ZevBot's source was not found. Set ZEV_SOURCE_DIR to it.")?,
    };
    if !source.join(".git").is_dir() {
        return Err("ZevBot's source folder is not a Git copy.".into());
    }
    let cargo = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cargo/bin/cargo")).filter(|p| p.is_file()).or_else(|| screen::on_path("cargo").then(|| "cargo".into())).ok_or("Rust (cargo) was not found for this user.")?;
    if !screen::on_path("git") {
        return Err("Git is not installed.".into());
    }
    if !writable(&programs) || !writable(&source) || !writable(&source.join(".git")) {
        return Err("This service may not write to ZevBot's folders.".into());
    }
    Ok(Place { source, programs, cargo })
}

/// Settings and keys of this server are not passed on to Git and the build.
fn tool(program: &Path) -> Command {
    let mut c = Command::new(program);
    c.env_clear().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    for key in ["PATH", "HOME", "CARGO_HOME", "RUSTUP_HOME", "HTTPS_PROXY", "HTTP_PROXY", "SSL_CERT_FILE", "TMPDIR"] {
        if let Some(value) = std::env::var_os(key) {
            c.env(key, value);
        }
    }
    c.env("GIT_TERMINAL_PROMPT", "0").env("LANG", "C.UTF-8");
    c
}
async fn finish(mut c: Command, minutes: u64) -> Result<Output, String> {
    tokio::time::timeout(Duration::from_secs(minutes * 60), c.output()).await.map_err(|_| "It took too long.")?.map_err(|e| e.to_string())
}
async fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut c = tool(Path::new("git"));
    // Hooks of this copy do not run.
    c.args(["-c", "core.hooksPath=/dev/null", "-C"]).arg(dir).args(args);
    let out = finish(c, 10).await?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).trim().into());
    }
    Err(last_line(&out.stderr))
}
fn last_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no reason given").chars().take(300).collect()
}

/// Takes the release into the Git copy, without changing its files yet.
async fn fetch(source: &Path, from: &str, tag: &str) -> Result<(), String> {
    if !git(source, &["status", "--porcelain", "--untracked-files=no"]).await?.is_empty() {
        return Err("Files of ZevBot were changed on this server. Commit or undo those changes, then update.".into());
    }
    let wanted = format!("refs/tags/{tag}:refs/tags/{tag}");
    let mut args = vec!["fetch", "--quiet", "--no-tags"];
    if git(source, &["rev-parse", "--is-shallow-repository"]).await? == "true" {
        args.push("--unshallow");
    }
    args.extend([from, &wanted]);
    git(source, &args).await.map_err(|e| format!("The new version could not be fetched: {e}"))?;
    let reference = format!("refs/tags/{tag}^{{commit}}");
    if git(source, &["merge-base", "--is-ancestor", "HEAD", &reference]).await.is_err() {
        return Err("This copy has changes of its own that the new version does not contain. Update it by hand with Git.".into());
    }
    Ok(())
}

/// Builds the release in a folder of its own, so the running version stays whole.
async fn build(at: &Place, work: &Path, tag: &str, version: &str) -> Result<PathBuf, String> {
    let (tree, target) = (work.join("source"), work.join("target"));
    let folder = tree.to_str().ok_or("The data folder's name cannot be used")?;
    let _ = git(&at.source, &["worktree", "remove", "--force", folder]).await;
    let _ = std::fs::remove_dir_all(&tree);
    git(&at.source, &["worktree", "prune"]).await?;
    git(&at.source, &["worktree", "add", "--quiet", "--detach", folder, &format!("refs/tags/{tag}")]).await?;
    let mut c = tool(Path::new("nice"));
    c.args(["-n", "10"]).arg(&at.cargo).args(["build", "--release", "--locked", "--quiet"]).env("CARGO_TARGET_DIR", &target).current_dir(&tree);
    let out = finish(c, 90).await;
    let _ = git(&at.source, &["worktree", "remove", "--force", folder]).await;
    let out = out?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        let why = text.lines().find(|l| l.starts_with("error")).unwrap_or("the build failed").chars().take(300).collect::<String>();
        return Err(format!("The new version could not be built: {why}"));
    }
    let built = target.join("release");
    let mut c = tool(&built.join("botd"));
    c.arg("--version");
    let says = finish(c, 1).await?;
    if String::from_utf8_lossy(&says.stdout).trim() != format!("ZevBot {version}") {
        return Err("The new version does not start on this server.".into());
    }
    Ok(built)
}

/// Puts the new programs in place. The old ones stay beside them as `<name>.previous`.
fn replace(built: &Path, programs: &Path) -> Result<(), String> {
    for name in PROGRAMS {
        std::fs::copy(built.join(name), programs.join(format!(".{name}.new"))).map_err(|e| format!("Cannot copy {name}: {e}"))?;
    }
    for name in PROGRAMS {
        let now = programs.join(name);
        if now.exists() {
            let old = programs.join(format!("{name}.previous"));
            let _ = std::fs::remove_file(&old);
            // The running program's file is linked, not moved: there is always one under its name.
            std::fs::hard_link(&now, &old).or_else(|_| std::fs::copy(&now, &old).map(drop)).map_err(|e| format!("Cannot keep the old {name}: {e}"))?;
        }
        std::fs::rename(programs.join(format!(".{name}.new")), &now).map_err(|e| format!("Cannot replace {name}: {e}"))?;
    }
    Ok(())
}

fn back_up(app: &AppState, version: &str) -> Result<(), String> {
    let folder = app.cfg.data_dir.join("backups");
    std::fs::create_dir_all(&folder).map_err(|_| "Cannot make a backup folder")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700));
    }
    let file = folder.join(format!("before-{version}.sqlite"));
    let _ = std::fs::remove_file(&file);
    app.db.conn().execute("VACUUM INTO ?", [file.to_string_lossy()]).map_err(|e| format!("The database could not be backed up: {e}"))?;
    Ok(())
}

async fn install(app: &AppState, at: &Place, from: &str, version: &str) -> Result<(), String> {
    let tag = format!("v{version}");
    report("working", "Fetching the new version…");
    fetch(&at.source, from, &tag).await?;
    report("working", "Building it. This takes several minutes; your bots go on working.");
    let work = app.cfg.data_dir.join("update");
    std::fs::create_dir_all(&work).map_err(|_| "Cannot make a folder for the update")?;
    let built = build(at, &work, &tag, version).await?;
    report("working", "Ready. Waiting for your bots to finish what they are doing…");
    let quiet = async {
        while !app.is_idle() {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    };
    let _ = tokio::time::timeout(WAIT_FOR_BOTS, quiet).await;
    back_up(app, version)?;
    git(&at.source, &["merge", "--quiet", "--ff-only", &format!("refs/tags/{tag}^{{commit}}")]).await?;
    replace(&built, &at.programs)
}

pub async fn update(State(app): State<AppState>, headers: HeaderMap, Json(v): Json<Value>) -> Res {
    owner_request(&headers)?;
    let release = latest(&app).filter(|r| v["version"] == r.version.as_str()).ok_or_else(|| bad("There is no such update. Check again."))?;
    let from = repository().map(|r| format!("https://github.com/{r}.git")).ok_or_else(|| bad("This copy of ZevBot does not say where its updates are"))?;
    let at = place().map_err(bad)?;
    {
        let mut now = PROGRESS.lock().unwrap_or_else(|e| e.into_inner());
        if now.as_ref().is_some_and(|p| matches!(p.state, "working" | "restarting")) {
            return Err(bad("The update is already running"));
        }
        *now = Some(Progress { state: "working", text: "Starting…".into() });
    }
    tokio::spawn(async move {
        match install(&app, &at, &from, &release.version).await {
            Ok(()) => {
                report("restarting", "Restarting…");
                tokio::time::sleep(Duration::from_secs(3)).await;
                restart(&app, &at.programs.join("botd")).await;
            }
            Err(e) => report("failed", &format!("{e} Nothing was replaced; the version you have goes on.")),
        }
    });
    Ok(Json(json!({"ok":true})))
}

/// Whether systemd starts this very process again when it ends.
async fn supervised() -> bool {
    let groups = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    let Some(unit) = groups.lines().last().and_then(|l| l.rsplit('/').next()).filter(|u| u.ends_with(".service")) else { return false };
    for scope in ["--system", "--user"] {
        let shown = Command::new("systemctl").args([scope, "show", unit, "-p", "MainPID", "-p", "Restart"]).stdin(Stdio::null()).stderr(Stdio::null()).output().await;
        let shown = shown.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        let ours = shown.lines().any(|l| l == format!("MainPID={}", std::process::id()));
        if ours && shown.lines().any(|l| matches!(l, "Restart=always" | "Restart=on-failure")) {
            return true;
        }
    }
    false
}

async fn restart(app: &AppState, program: &Path) -> ! {
    let supervised = supervised().await;
    app.shutdown();
    let quiet = async {
        while !app.is_idle() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(6), quiet).await;
    if !supervised {
        // Nobody would start it again: become the new version in place.
        use std::os::unix::process::CommandExt;
        let problem = std::process::Command::new(program).args(std::env::args_os().skip(1)).exec();
        eprintln!("The new version could not be started: {problem}");
    }
    std::process::exit(1) // systemd restarts after a failure with either setting
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared_by_number() {
        assert!(numbers("v0.10.0") > numbers("0.9.9"));
        for odd in ["1.0", "1.0.0-beta", "1.0.0.0", "v", "1..0", "+1.0.0"] {
            assert_eq!(numbers(odd), None, "{odd}");
        }
        assert!(!newer(VERSION));
        let r = |tag: &str, pre: bool| release(&json!({"tag_name":tag,"prerelease":pre,"body":"New","html_url":"https://evil.example"}), "a/b");
        assert_eq!(r("v9.0.0", false).unwrap().url, "https://github.com/a/b/releases/tag/v9.0.0");
        assert!(r("v9.0.0", true).is_none() && r("--upload-pack=x", false).is_none());
    }

    #[test]
    fn a_star_is_asked_for_late_and_at_most_twice() {
        let new = Star::default();
        assert!(star_due(&new, 4 * DAY, 0, 2, 20));
        assert!(!star_due(&new, 2 * DAY, 0, 2, 20) && !star_due(&new, 4 * DAY, 0, 1, 20) && !star_due(&new, 4 * DAY, 0, 2, 19));
        assert!(!star_due(&Star { asked: 1, after: 9 * DAY, settled: false }, 4 * DAY, 0, 5, 99));
        assert!(!star_due(&Star { asked: 2, ..Star::default() }, 99 * DAY, 0, 5, 99));
        let mut s = Star::default();
        let shown = (0..400).filter(|day| {
            let due = star_due(&s, day * DAY, 0, 5, 99);
            if due { s.shown(day * DAY) }
            due
        });
        assert_eq!(shown.collect::<Vec<_>>(), [3, 17], "two times and never again");
        assert!(!star_due(&Star { settled: true, ..Star::default() }, 99 * DAY, 0, 5, 99));
    }

    /// A small project stands in for ZevBot: its programs only print their version.
    #[tokio::test]
    async fn an_update_is_built_beside_and_then_replaces() {
        let cargo = std::env::var_os("CARGO").map(PathBuf::from).filter(|p| p.is_file());
        let (Some(cargo), true) = (cargo, screen::on_path("git")) else { return };
        let root = std::env::temp_dir().join(format!("zev-update-{}", crate::short_id()));
        let (origin, copy, programs) = (root.join("origin"), root.join("copy"), root.join("programs"));
        std::fs::create_dir_all(origin.join("server/src")).unwrap();
        std::fs::create_dir_all(&programs).unwrap();
        let run = |dir: &Path, args: &[&str]| {
            let ok = std::process::Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"]).args(args).output().unwrap();
            assert!(ok.status.success(), "{args:?}: {}", String::from_utf8_lossy(&ok.stderr));
        };
        let write = |version: &str| {
            let bins: String = PROGRAMS.iter().map(|p| format!("[[bin]]\nname = \"{p}\"\npath = \"src/main.rs\"\n")).collect();
            std::fs::write(origin.join("server/Cargo.toml"), format!("[package]\nname = \"botd\"\nversion = \"{version}\"\nedition = \"2024\"\n{bins}")).unwrap();
            std::fs::write(origin.join("Cargo.toml"), "[workspace]\nmembers = [\"server\"]\nresolver = \"3\"\n").unwrap();
            std::fs::write(origin.join("Cargo.lock"), format!("version = 4\n\n[[package]]\nname = \"botd\"\nversion = \"{version}\"\n")).unwrap();
            std::fs::write(origin.join("server/src/main.rs"), "fn main() { println!(\"ZevBot {}\", env!(\"CARGO_PKG_VERSION\")); }").unwrap();
            run(&origin, &["add", "-A"]);
            run(&origin, &["commit", "-qm", version]);
            run(&origin, &["tag", &format!("v{version}")]);
        };
        run(&origin, &["init", "-q", "-b", "main"]);
        write("1.0.0");
        run(&root, &["clone", "-q", "--no-tags", origin.to_str().unwrap(), "copy"]);
        write("1.1.0");
        std::fs::write(programs.join("botd"), "old").unwrap();

        let at = Place { source: copy.clone(), programs: programs.clone(), cargo };
        let from = origin.to_str().unwrap();
        // A changed file is the owner's work: hands off.
        let readme = copy.join("server/src/main.rs");
        let original = std::fs::read_to_string(&readme).unwrap();
        std::fs::write(&readme, "// mine").unwrap();
        assert!(fetch(&copy, from, "v1.1.0").await.unwrap_err().contains("were changed"));
        std::fs::write(&readme, original).unwrap();

        let app = crate::ai::tests::app(&root.join("data"));
        install(&app, &at, from, "1.1.0").await.unwrap();
        let says = std::process::Command::new(programs.join("botd")).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&says.stdout).trim(), "ZevBot 1.1.0");
        assert_eq!(std::fs::read_to_string(programs.join("botd.previous")).unwrap(), "old");
        assert!(std::fs::read_to_string(copy.join("server/Cargo.toml")).unwrap().contains("1.1.0"));
        assert!(root.join("data/backups/before-1.1.0.sqlite").is_file());

        // A copy with commits of its own is not touched either.
        run(&copy, &["commit", "-q", "--allow-empty", "-m", "own"]);
        write("1.2.0");
        assert!(fetch(&copy, from, "v1.2.0").await.unwrap_err().contains("changes of its own"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
