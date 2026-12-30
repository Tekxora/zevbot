//! Persistent per-bot computers with a private broker-to-worker control channel.
use crate::AppState;
use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    process::{Child, Command},
};
struct Sandbox {
    child: Child,
    channel: std::sync::Arc<tokio::sync::Mutex<UnixStream>>,
    used: Instant,
    /// The computer's network namespace, which identifies its processes from the host.
    network: Option<u64>,
}
/// A port of a Bot's computer opened for the trusted browser.
pub struct Preview {
    /// Host path of the socket the computer listens on.
    pub socket: PathBuf,
    /// Network namespace that must own the listener.
    pub network: u64,
}

/// The network namespace of a host process, if it can be read.
pub fn network_of(pid: i32) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(format!("/proc/{pid}/ns/net")).ok().map(|m| m.ino())
}
static LIVE: tokio::sync::Mutex<Option<HashMap<(PathBuf, String), Sandbox>>> =
    tokio::sync::Mutex::const_new(None);
fn key(app: &AppState, bot: &str) -> (PathBuf, String) {
    (app.cfg.data_dir.clone(), bot.into())
}
pub async fn execute(
    app: &AppState,
    bot: &str,
    script: &str,
    seconds: u64,
) -> Result<serde_json::Value, String> {
    execute_env(app, bot, script, seconds, &[]).await
}

/// Same as [`execute`], with extra environment for this command only.
pub async fn execute_env(
    app: &AppState,
    bot: &str,
    script: &str,
    seconds: u64,
    env: &[(String, String)],
) -> Result<serde_json::Value, String> {
    let mut request = serde_json::json!({"command":script,"seconds":seconds});
    if !env.is_empty() {
        request["env"] = serde_json::json!(env.iter().cloned().collect::<std::collections::BTreeMap<_, _>>());
    }
    let killed = crate::cgroups::kills(bot);
    let mut reply = send(app, bot, request, seconds).await?.0;
    if crate::cgroups::kills(bot) > killed {
        reply["memory"] = serde_json::json!("The system ended a process of your computer because it used too much memory. Do the work in smaller parts (fewer workers, lower resolution at once, one render at a time), or on a Colab GPU. Do not run the same command again unchanged.");
    }
    Ok(reply)
}

/// Lets the trusted browser reach a port of the Bot's computer (a dev or production server).
pub async fn preview(app: &AppState, bot: &str, port: u16) -> Result<Preview, String> {
    let (reply, network) = send(app, bot, serde_json::json!({"preview": port}), 5).await?;
    if let Some(error) = reply["error"].as_str() {
        return Err(error.into());
    }
    let name = format!("{port}.sock");
    if reply["output"].as_str() != Some(&format!("/outputs/.preview/{name}")) {
        return Err("Development computer returned no preview".into());
    }
    let network = network.ok_or("Cannot identify the development computer")?;
    let socket = app.cfg.data_dir.join("outputs").join(bot).join(".preview").join(name);
    Ok(Preview { socket, network })
}

async fn send(
    app: &AppState,
    bot: &str,
    request: serde_json::Value,
    seconds: u64,
) -> Result<(serde_json::Value, Option<u64>), String> {
    let (channel, network) = {
        let mut all = LIVE.lock().await;
        let all = all.get_or_insert_default();
        let k = key(app, bot);
        if all
            .get_mut(&k)
            .is_some_and(|s| !matches!(s.child.try_wait(), Ok(None)))
        {
            all.remove(&k);
        }
        if !all.contains_key(&k) {
            all.insert(k.clone(), start(app, bot).await?);
        }
        let sandbox = all.get_mut(&k).unwrap();
        sandbox.used = Instant::now();
        (sandbox.channel.clone(), sandbox.network)
    };
    let mut stream = channel.lock().await;
    let request = request.to_string() + "\n";
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|_| "Development computer disconnected")?;
    let mut line = String::new();
    tokio::time::timeout(
        Duration::from_secs(seconds + 3),
        BufReader::new((&mut *stream).take(300001)).read_line(&mut line),
    )
    .await
    .map_err(|_| "Action timed out. Check external outcomes before repeating.")?
    .map_err(|_| "Development computer disconnected")?;
    if line.len() > 300000 {
        return Err("Command output exceeded its limit".into());
    }
    let reply = serde_json::from_str(&line).map_err(|_| "Development computer returned no result")?;
    Ok((reply, network))
}
async fn start(app: &AppState, bot: &str) -> Result<Sandbox, String> {
    let root = cap_std::fs::Dir::open_ambient_dir(&app.cfg.workspace, cap_std::ambient_authority())
        .map_err(|_| "Workspace unavailable")?;
    root.create_dir_all(".zev-files")
        .map_err(|_| "Cannot prepare private Library mount")?;
    if !root
        .symlink_metadata(".zev-files")
        .is_ok_and(|m| m.is_dir())
    {
        return Err("Library directory must not be a symlink".into());
    }
    let mut c = Command::new("bwrap");
    c.env_clear()
        .env("PATH", "/opt/zev-runtime/bin:/usr/bin:/bin")
        .env("HOME", "/tmp")
        .env("TMPDIR", "/tmp")
        .env("HTTP_PROXY", "http://127.0.0.1:18080")
        .env("HTTPS_PROXY", "http://127.0.0.1:18080")
        .env("http_proxy", "http://127.0.0.1:18080")
        .env("https_proxy", "http://127.0.0.1:18080")
        .env("NO_PROXY", "localhost,127.0.0.1,::1")
        .env("no_proxy", "localhost,127.0.0.1,::1")
        .env("TZ", crate::env("TZ", "UTC"))
        .args([
            "--unshare-all",
            "--die-with-parent",
            "--new-session",
            "--cap-drop",
            "ALL",
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/bin",
            "/bin",
            "--symlink",
            "usr/sbin",
            "/sbin",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
            "--dir",
            "/etc",
        ]);
    for path in [
        "/etc/ssl/certs",
        "/etc/alternatives",
        "/etc/ld.so.cache",
        "/etc/localtime",
        "/etc/passwd",
        "/etc/group",
        "/opt/zev-runtime",
        // Document tools: fonts for PDFs and charts, LibreOffice's settings, matplotlib's defaults.
        "/etc/fonts",
        "/etc/libreoffice",
        "/etc/matplotlibrc",
        "/etc/mime.types",
        "/etc/papersize",
    ] {
        c.args(["--ro-bind-try", path, path]);
    }
    let output = app.cfg.data_dir.join("outputs").join(bot);
    tokio::fs::create_dir_all(&output)
        .await
        .map_err(|_| "Cannot open scratch output folder")?;
    c.arg("--ro-bind")
        .arg(&app.cfg.workspace)
        .arg("/workspace")
        .arg("--bind")
        .arg(output)
        .arg("/outputs")
        .arg("--ro-bind")
        .arg(app.cfg.data_dir.join("egress.sock"))
        .arg("/egress.sock")
        .arg("--ro-bind-try")
        .arg(app.cfg.data_dir.join("claude-relay.sock"))
        .arg("/claude-relay.sock")
        .arg("--ro-bind")
        .arg(app.cfg.bin_dir.join("zev-egress"))
        .arg("/zev-egress")
        .args(["--tmpfs", "/workspace/.zev-files"]);
    // Uploaded files are model inputs. Received files can contain private recordings.
    for b in app.db.bots() {
        let sent = app
            .cfg
            .workspace
            .join(".zev-files")
            .join(&b.id)
            .join("sent");
        if sent.is_dir() {
            c.arg("--ro-bind")
                .arg(sent)
                .arg(format!("/workspace/.zev-files/{}/sent", b.id));
        }
    }

    let sockets = app.cfg.data_dir.join("computers");
    tokio::fs::create_dir_all(&sockets)
        .await
        .map_err(|_| "Cannot prepare computer control")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&sockets, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| "Cannot protect computer control")?;
    }
    let path = sockets.join(format!("{bot}.sock"));
    let _ = tokio::fs::remove_file(&path).await;
    let listener = UnixListener::bind(&path).map_err(|_| "Cannot bind computer control")?;
    c.arg("--ro-bind").arg(&path).arg("/control.sock").args(["--chdir", "/workspace"]);
    // Commands, builds and preview servers share one thread budget per computer. It is counted
    // inside the computer's own user namespace, so a heavy build fails its own forks before it
    // can use up the service's task limit that ZevBot's runtime and browser need.
    if std::path::Path::new("/usr/bin/prlimit").exists() {
        c.arg("/usr/bin/prlimit").arg(nproc_limit_arg());
    }
    c.args([
        "/usr/bin/setpriv",
        "--no-new-privs",
        "/zev-egress",
        "--computer",
    ]);
    c.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    crate::cgroups::confine(&mut c, bot);
    let child = c
        .spawn()
        .map_err(|_| "Cannot start isolated development computer")?;
    let (channel, _) = tokio::time::timeout(Duration::from_secs(8), listener.accept())
        .await
        .map_err(|_| "Development computer startup timed out")?
        .map_err(|_| "Development computer disconnected")?;
    // Only the worker connects before untrusted commands start; close its listener.
    drop(listener);
    let _ = tokio::fs::remove_file(path).await;
    let network = channel.peer_cred().ok().and_then(|c| c.pid()).and_then(network_of);
    Ok(Sandbox {
        child,
        channel: std::sync::Arc::new(tokio::sync::Mutex::new(channel)),
        used: Instant::now(),
        network,
    })
}
/// Tasks (processes and threads) one computer may run at once (ZEV_COMPUTER_TASKS).
pub fn nproc_limit() -> u64 {
    std::env::var("ZEV_COMPUTER_TASKS").ok().and_then(|v| v.parse().ok()).filter(|n| *n >= 64).unwrap_or(512)
}
fn nproc_limit_arg() -> String {
    let n = nproc_limit();
    format!("--nproc={n}:{n}")
}
pub async fn stop(app: &AppState, bot: &str) {
    // Automatic stops (a stalled, timed-out or cancelled run, a failed shell action) leave the
    // computers in `keepComputers` up, so a background full-video render survives.
    if crate::install::keeps_computer(bot) {
        return;
    }
    stop_now(app, bot).await;
}
/// Explicit Stop by the user: stops the bot's computer even when it is kept on.
pub async fn stop_explicit(app: &AppState, bot: &str) {
    stop_now(app, bot).await;
}
async fn stop_now(app: &AppState, bot: &str) {
    if let Some(all) = LIVE.lock().await.as_mut() {
        all.remove(&key(app, bot));
    }
    crate::egress::close_previews(&app.cfg.data_dir.join("outputs").join(bot));
}
/// The owner is looking at this bot's computer: a preview it shows must not go away meanwhile.
pub async fn touch(app: &AppState, bot: &str) {
    if let Some(s) = LIVE.lock().await.as_mut().and_then(|all| all.get_mut(&key(app, bot))) {
        s.used = Instant::now();
    }
}

pub async fn reap(app: &AppState) {
    if let Some(all) = LIVE.lock().await.as_mut() {
        // A kept computer must not shut down while a render runs as a background job after the
        // bot's run has ended.
        let keep = crate::install::load().keep_computers;
        all.retain(|(_, id), s| keep.contains(id) || app.works(id) || s.used.elapsed() < Duration::from_secs(1800));
    }
}
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    async fn execute(app: &AppState, bot: &str, script: &str) -> String {
        let value = super::execute(app, bot, script, 5).await.unwrap();
        assert!(value["error"].is_null(), "{value}");
        value["output"]
            .as_str()
            .unwrap()
            .strip_prefix("Exit: 0\n")
            .unwrap()
            .into()
    }
    #[tokio::test]
    async fn isolated_computers_persist_and_stop_independently() {
        let root = std::env::temp_dir().join(format!("zev-computer-test-{}", crate::short_id()));
        std::fs::create_dir_all(root.join("workspace")).unwrap();
        std::fs::create_dir_all(root.join("data")).unwrap();
        let executable = std::env::current_exe().unwrap();
        let bin = executable
            .ancestors()
            .find(|dir| dir.join("zev-egress").is_file())
            .expect("Build the zev-egress binary before Linux namespace tests")
            .to_path_buf();
        assert!(
            bin.join("zev-egress").is_file(),
            "Build the zev-egress binary before Linux namespace tests"
        );
        let app = crate::runner::App::new(
            crate::db::Db::open(std::path::Path::new(":memory:")).unwrap(),
            crate::runner::Config {
                data_dir: root.join("data"),
                workspace: root.join("workspace"),
                user_name: "Owner".into(),
                bin_dir: bin,
                api_url: "http://localhost".into(),
                bot_token: "test".into(),
                run_timeout: Duration::from_secs(60),
                default_harness: "pi".into(),
            },
            None,
        );
        crate::egress::start(&app.cfg.data_dir).await.unwrap();
        execute(&app,"a","printf FIRST >/tmp/proof; python3 -m http.server 8989 --bind 127.0.0.1 >/tmp/server.log 2>&1 &\n").await;
        // Wait for the server to listen: a loaded host can take more than a moment.
        execute(&app,"a","for i in $(seq 100); do curl --noproxy '*' -s -o /dev/null http://127.0.0.1:8989 && break; sleep 0.1; done\n").await;
        let out=execute(&app,"a","cat /tmp/proof; curl --noproxy '*' -s -o /dev/null -w '%{http_code}' http://127.0.0.1:8989; grep -E \"CapEff|NoNewPrivs\" /proc/self/status; test ! -e /home; ! touch /workspace/forbidden\n").await;
        assert!(out.contains("FIRST200"), "{out}");
        assert!(out.contains("CapEff:\t0000000000000000"), "{out}");
        assert!(out.contains("NoNewPrivs:\t1"), "{out}");
        assert_eq!(
            execute(
                &app,
                "b",
                "test ! -e /tmp/proof; printf SECOND >/tmp/proof; cat /tmp/proof\n"
            )
            .await,
            "SECOND"
        );
        // The trusted browser reaches a port of the computer only through its preview URL.
        let url = crate::egress::open_preview(preview(&app, "a", 8989).await.unwrap());
        let proxy = format!("http://127.0.0.1:{}", crate::egress::browser_proxy().unwrap());
        let browser = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(&proxy).unwrap())
            .build()
            .unwrap();
        let page = browser.get(&url).send().await.unwrap();
        assert_eq!(page.status(), 200);
        assert!(page.text().await.unwrap().contains("Directory listing"));
        for blocked in ["http://127.0.0.1:8989/", "http://unknown.zev-preview.invalid/"] {
            let status = browser.get(blocked).send().await.map(|r| r.status().as_u16()).unwrap_or(0);
            assert_ne!(status, 200, "{blocked}");
        }
        // A link in the Bot's folder to a host socket is refused: the listener is not its computer.
        let host_socket = root.join("host.sock");
        let host = std::os::unix::net::UnixListener::bind(&host_socket).unwrap();
        let fake = root.join("data/outputs/b/.preview");
        std::fs::create_dir_all(&fake).unwrap();
        std::os::unix::fs::symlink(&host_socket, fake.join("9000.sock")).unwrap();
        let b = preview(&app, "b", 9001).await.unwrap();
        let forged = crate::egress::open_preview(Preview { socket: fake.join("9000.sock"), network: b.network });
        assert_eq!(browser.get(&forged).send().await.unwrap().status(), 403);
        drop(host);
        stop(&app, "a").await;
        assert_eq!(browser.get(&url).send().await.unwrap().status(), 403);
        assert_eq!(
            execute(&app, "a", "test ! -e /tmp/proof; printf RESET\n").await,
            "RESET"
        );
        assert_eq!(execute(&app, "b", "cat /tmp/proof\n").await, "SECOND");
        stop(&app, "a").await;
        stop(&app, "b").await;
        std::fs::remove_dir_all(root).unwrap();
    }
}
