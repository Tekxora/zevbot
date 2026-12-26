//! A ready preview of a Next.js app inside the bot's computer (`preview` with recipe next): the
//! app's dev server behind a small gateway that serves a stub API, on fresh free ports, with
//! the preview hostname working for server-side fetches. Run 309 spent 75 minutes on preview
//! plumbing (13 production builds, EADDRINUSE, a preview hostname that did not resolve inside
//! the computer). Everything runs in the computer's own network namespace: it has no route to
//! the server's databases or the live blue-green colours, and the preload refuses the
//! hosts of the owner's live websites, so a preview never reads or writes real data.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

pub const DIR: &str = "/tmp/zev-preview";
const GATEWAY: &str = include_str!("../preview/gateway.cjs");
const PRELOAD: &str = include_str!("../preview/net.cjs");
const WAIT: &str = include_str!("../preview/wait.cjs");
const PORTS: &str = include_str!("../preview/ports.cjs");
/// Seconds the tool waits for the first page (the first dev compile of a big page takes a while).
pub const READY_SECONDS: u64 = 300;

/// Stops earlier preview servers in this computer, including ones started by hand, so ports and
/// memory are free. Runs from a file: its own command line never matches what it looks for.
const STOP: &str = r#"D=/tmp/zev-preview
for f in "$D"/*.pid; do [ -f "$f" ] || continue; p=$(cat "$f"); kill -TERM -- "-$p" 2>/dev/null; kill -TERM "$p" 2>/dev/null; done
for p in /proc/[0-9]*; do
  n=${p#/proc/}; [ "$n" = "$$" ] && continue; [ "$n" = "$PPID" ] && continue
  c=$(tr '\0' ' ' < "$p/cmdline" 2>/dev/null) || continue
  case "$c" in *"next dev"*|*"next start"*|*next-server*|*"next/dist/bin/next"*|*zev-preview/gateway*) kill -TERM "$n" 2>/dev/null;; esac
done
sleep 1
rm -f "$D"/*.pid
echo stopped
"#;

#[derive(Debug, PartialEq)]
pub struct Recipe {
    pub cwd: String,
    pub path: String,
    pub build: bool,
    pub fixtures: Value,
    pub env: Vec<(String, String)>,
    /// Cookies the gateway adds, from the repository's own recipe.
    pub cookies: String,
}

fn live(text: &str) -> bool {
    let t = text.to_lowercase();
    crate::install::live_hosts().iter().any(|h| t.contains(h))
}

/// Reads the tool arguments of recipe next.
pub fn recipe(v: &Value) -> Result<Recipe, String> {
    let cwd = v["cwd"].as_str().ok_or("Give cwd: the app folder in your working copy, e.g. /outputs/work/Acme/dashboard")?;
    if !cwd.starts_with("/outputs/work/") || cwd.contains("..") || cwd.contains(['\'', '"', '`', '$', '\n']) {
        return Err("cwd must be an app folder under /outputs/work/".into());
    }
    let path = v["path"].as_str().unwrap_or("/");
    if !path.starts_with('/') || path.contains(char::is_whitespace) || path.contains(['\'', '"', '`', '$']) {
        return Err("path must be a page path such as /appearance".into());
    }
    let own = crate::install::preview_of_folder(cwd).unwrap_or_default();
    let mut fixtures = own.fixtures;
    if let Some(extra) = v.get("fixtures") {
        let extra = extra.as_object().ok_or("fixtures is an object: {\"GET /path\": answer}")?;
        for (key, value) in extra {
            fixtures.insert(key.clone(), value.clone());
        }
    }
    let mut env = Vec::new();
    if let Some(extra) = v.get("env").and_then(Value::as_object) {
        for (name, value) in extra {
            let value = value.as_str().ok_or("env values are strings")?;
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') || name.starts_with("ZEV_") || name == "NODE_OPTIONS" {
                return Err(format!("env name {name} is not allowed"));
            }
            if live(value) {
                return Err("A preview never points at the owner's live websites; use fixtures instead.".into());
            }
            env.push((name.clone(), value.to_string()));
        }
    }
    Ok(Recipe { cwd: cwd.to_string(), path: path.to_string(), build: v["mode"] == "build", fixtures: Value::Object(fixtures), env, cookies: own.cookies })
}

fn write(name: &str, content: &str) -> String {
    format!("printf %s {} | base64 -d > {DIR}/{name}", STANDARD.encode(content))
}

fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Stops old servers, writes the gateway, preload and fixtures, and prints "PORTS <gateway> <app>".
pub fn setup_command(recipe: &Recipe) -> String {
    [
        format!("mkdir -p {DIR}"),
        write("stop.sh", STOP),
        format!("sh {DIR}/stop.sh >/dev/null 2>&1"),
        write("gateway.cjs", GATEWAY),
        write("net.cjs", PRELOAD),
        write("wait.cjs", WAIT),
        write("ports.cjs", PORTS),
        write("fixtures.json", &serde_json::to_string_pretty(&recipe.fixtures).unwrap_or_default()),
        format!(": > {DIR}/requests.log"),
        format!("echo PORTS $(node {DIR}/ports.cjs)"),
    ]
    .join(" && ")
}

pub fn ports(out: &Value) -> Option<(u16, u16)> {
    let text = out["output"].as_str()?;
    let line = text.lines().find_map(|l| l.trim().strip_prefix("PORTS "))?;
    let mut it = line.split_whitespace().map(|p| p.parse::<u16>().ok());
    Some((it.next()??, it.next()??))
}

/// The environment of the app: every API base points at the stub, the preview hostname works
/// for server-side fetches, and live hosts are refused (see preview/net.cjs).
pub fn app_env(recipe: &Recipe, gateway: u16, url: &str) -> Vec<(String, String)> {
    let base = url.trim_end_matches('/');
    let mut env = vec![
        ("NODE_OPTIONS".into(), format!("--require {DIR}/net.cjs --max-old-space-size=2048")),
        ("ZEV_PREVIEW_GATEWAY".into(), format!("http://127.0.0.1:{gateway}")),
        ("ZEV_PREVIEW_LIVE".into(), crate::install::live_hosts().join(",")),
        ("NEXT_TELEMETRY_DISABLED".into(), "1".into()),
        ("NEXT_PUBLIC_API_URL".into(), format!("{base}/api-stub")),
        ("DASHBOARD_INTERNAL_API_URL".into(), format!("http://127.0.0.1:{gateway}/api-stub")),
        ("NEXT_PUBLIC_DASHBOARD_URL".into(), base.to_string()),
        ("NEXT_PUBLIC_MARKETING_URL".into(), format!("{base}/__zev/marketing")),
    ];
    for (name, value) in &recipe.env {
        env.retain(|(n, _)| n != name);
        env.push((name.clone(), value.clone()));
    }
    env
}

/// Starts the gateway and the app, each in its own session so stop ends their children too.
pub fn start_command(recipe: &Recipe, gateway: u16, app: u16, url: &str) -> String {
    let exports: Vec<String> = app_env(recipe, gateway, url).iter().map(|(n, v)| format!("export {n}={}", quoted(v))).collect();
    let server = if recipe.build {
        format!("npx --no-install next build && exec npx --no-install next start --port {app} --hostname 127.0.0.1")
    } else {
        format!("exec npx --no-install next dev --port {app} --hostname 127.0.0.1")
    };
    let script = format!(
        "cd {cwd}\n(ZEV_PREVIEW_GATEWAY_PORT={gateway} ZEV_PREVIEW_APP_PORT={app} ZEV_PREVIEW_COOKIES={cookies} setsid node {DIR}/gateway.cjs > {DIR}/gateway.log 2>&1 < /dev/null & echo $! > {DIR}/gateway.pid)\n{exports}\nCPUS=\"\"; command -v taskset >/dev/null 2>&1 && CPUS=\"taskset -c {cpus}\"\n(setsid nice -n 10 $CPUS sh -c {server} > {DIR}/app.log 2>&1 < /dev/null & echo $! > {DIR}/app.pid)\necho started\n",
        cwd = quoted(&recipe.cwd),
        cookies = quoted(&recipe.cookies),
        exports = exports.join("\n"),
        cpus = crate::workload::BUILD_CPUS,
        server = quoted(&server),
    );
    format!("mkdir -p {DIR} && {} && sh {DIR}/start.sh", write("start.sh", &script))
}

/// Waits for the page through the gateway; prints the wait result, the app log's end and the
/// API calls the stub had no fixture for.
pub fn wait_command(gateway: u16, path: &str, seconds: u64) -> String {
    format!(
        "node {DIR}/wait.cjs {gateway} {path} {seconds} {DIR}/app.pid; echo @@LOG; tail -n 25 {DIR}/app.log 2>/dev/null; echo @@MISSES; grep MISS {DIR}/requests.log 2>/dev/null | cut -d' ' -f3- | sort -u | head -30",
        path = quoted(path)
    )
}

pub fn stop_command() -> String {
    format!("mkdir -p {DIR} && {} && sh {DIR}/stop.sh", write("stop.sh", STOP))
}

/// The tool result: the URL to open, whether the page answered, and what to fix if not.
pub fn result(url: &str, path: &str, out: &Value) -> Value {
    let text = out["output"].as_str().unwrap_or("");
    let (head, rest) = text.split_once("@@LOG").unwrap_or((text, ""));
    let (log, misses) = rest.split_once("@@MISSES").unwrap_or((rest, ""));
    let waited: Value = head.lines().rev().find_map(|l| serde_json::from_str(l.trim()).ok()).unwrap_or(json!({"ready":false}));
    let ready = waited["ready"] == true;
    let misses: Vec<&str> = misses.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let page = format!("{}{}", url.trim_end_matches('/'), path);
    let mut v = json!({
        "url": page,
        "ready": ready,
        "status": waited["status"],
        "seconds": waited["seconds"],
        "stub": "API calls go to a stub inside your computer (fixtures in /tmp/zev-preview/fixtures.json, re-read on every request). Unknown GETs answer {}, other methods {\"ok\":true}. Add answers with preview recipe next and fixtures, or edit that file. No live data is used or changed.",
    });
    if !misses.is_empty() {
        v["stub_misses"] = json!(misses);
    }
    if ready {
        v["note"] = json!("Open url with the browser tool, take the screenshots, and check the page. The dev server recompiles on file changes; no rebuild is needed. If the owner asked for screenshots, send them with share_file. If the owner asked for a preview link, write url in your reply as a Markdown link, like [Preview](url): it opens full screen inside ZevBot, live on your computer. The preview stays up while the owner looks at it.");
    } else {
        v["error"] = json!(if waited["exited"] == true { "The app server exited; see log." } else { "The page did not answer in time; see log." });
        v["log"] = json!(log.trim());
    }
    v
}

/// How to preview a repository, added to its code map in the model's context: the note the owner
/// wrote for it in install.json.
pub fn map_note(repository: &str) -> Option<String> {
    crate::install::preview_of_repository(repository).map(|p| p.note).filter(|n| !n.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipe_points_every_api_at_the_stub_and_never_at_live_services() {
        let r = recipe(&json!({"recipe":"next","cwd":"/outputs/work/Acme/dashboard","path":"/appearance","fixtures":{"GET /zev/themes":[{"id":"t1"}]}})).unwrap();
        assert!(r.cookies == "session=zev-preview" && !r.build);
        assert_eq!(r.fixtures["GET /zev/themes"][0]["id"], "t1");
        assert_eq!(r.fixtures["GET /me"]["user"]["id"], "preview-user", "the repository's own fixtures are used");
        let env = app_env(&r, 41001, "http://abc.zev-preview.invalid/");
        let get = |n: &str| env.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str()).unwrap();
        assert_eq!(get("NEXT_PUBLIC_API_URL"), "http://abc.zev-preview.invalid/api-stub");
        assert_eq!(get("DASHBOARD_INTERNAL_API_URL"), "http://127.0.0.1:41001/api-stub");
        assert!(get("NODE_OPTIONS").contains("--require /tmp/zev-preview/net.cjs"));
        assert!(env.iter().all(|(k, v)| k == "ZEV_PREVIEW_LIVE" || !live(v)), "{env:?}");
        assert!(get("ZEV_PREVIEW_LIVE").contains("acme.example"));
        for bad in [
            json!({"cwd":"/outputs/work/Acme/dashboard","env":{"NEXT_PUBLIC_API_URL":"https://app.acme.example/api"}}),
            json!({"cwd":"/outputs/work/Acme/dashboard","env":{"NODE_OPTIONS":"x"}}),
            json!({"cwd":"/home/site/htdocs"}),
            json!({"cwd":"/outputs/work/../../etc"}),
            json!({"cwd":"/outputs/work/Acme/dashboard","path":"/a b"}),
        ] {
            assert!(recipe(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn commands_use_fresh_ports_and_stop_old_servers_first() {
        let r = recipe(&json!({"cwd":"/outputs/work/Acme/dashboard"})).unwrap();
        let setup = setup_command(&r);
        assert!(setup.find("stop.sh >/dev/null").unwrap() < setup.find("ports.cjs)").unwrap());
        assert!(!setup.contains("next dev"), "the stop script must not match its own command line");
        assert_eq!(ports(&json!({"output":"Exit: 0\nPORTS 41001 41002\n"})), Some((41001, 41002)));
        assert_eq!(ports(&json!({"output":"Exit: 1\n"})), None);
        let start = start_command(&r, 41001, 41002, "http://abc.zev-preview.invalid/");
        let script = String::from_utf8(STANDARD.decode(start.split_whitespace().nth(6).unwrap()).unwrap()).unwrap();
        assert!(script.contains("next dev --port 41002 --hostname 127.0.0.1"), "{script}");
        assert!(script.contains("ZEV_PREVIEW_GATEWAY_PORT=41001 ZEV_PREVIEW_APP_PORT=41002"), "{script}");
        assert!(script.contains("session=zev-preview"), "{script}");
        assert!(!script.contains("rm -rf"), "the .next cache stays");
    }

    #[test]
    fn the_code_map_says_how_to_preview() {
        let note = map_note("acme-inc/Acme").unwrap();
        assert!(note.contains("/outputs/work/Acme/dashboard"));
        assert_eq!(map_note("acme-inc/other"), None);
    }

    #[test]
    fn results_say_what_to_open_or_what_broke() {
        let ok = result("http://abc.zev-preview.invalid/", "/appearance", &json!({"output":"Exit: 0\n{\"ready\":true,\"status\":200,\"seconds\":41,\"exited\":false}\n@@LOG\nready\n@@MISSES\nGET /zev/themes\n"}));
        assert_eq!(ok["url"], "http://abc.zev-preview.invalid/appearance");
        assert_eq!(ok["ready"], true);
        assert_eq!(ok["stub_misses"][0], "GET /zev/themes");
        assert!(ok.get("error").is_none());
        let broken = result("http://abc.zev-preview.invalid/", "/", &json!({"output":"Exit: 0\n{\"ready\":false,\"status\":0,\"seconds\":3,\"exited\":true}\n@@LOG\nError: Cannot find module 'next'\n@@MISSES\n"}));
        assert_eq!(broken["ready"], false);
        assert!(broken["error"].as_str().unwrap().contains("exited"));
        assert!(broken["log"].as_str().unwrap().contains("Cannot find module"));
    }
}
