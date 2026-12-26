//! Keeps heavy work in the bot's computer cheap and in the open: builds run as background jobs
//! that the model waits on with `job` status, one heavy build at a time, the Next.js cache stays,
//! and shell sleep-polling loops are refused. Run 309 lost 39.5 minutes to 44 sleep-polls and
//! rebuilt the dashboard from scratch 13 times (each after `rm -rf .next`).
use std::collections::HashMap;
use std::sync::Mutex;

/// Sleeps this long or longer inside one shell command are polling, not a pause.
const POLL_SLEEP_SECONDS: f64 = 20.0;
/// CPUs a heavy build may use, so the production sites on the same server keep the rest.
pub const BUILD_CPUS: &str = "0,1";

pub const SLEEP_POLL: &str = "Refused: this command sleeps to wait for something. Start long work with `job` start and wait for it with `job` status and wait (up to 600 seconds): it returns as soon as the job ends. For a preview server use `preview` with recipe next, which waits until the page answers.";
pub const CACHE_WIPE: &str = "Refused: keep the .next folder. It is the build cache; Next.js rebuilds only what changed, so deleting it makes every build start from zero (run 309 lost an hour that way). If a build really fails because of a corrupt cache, say so in the report with the exact error.";
pub const SERVER_JOB: &str = "Refused: app servers for a preview start with `preview` recipe next (it picks free ports, adds the stub API and waits for the page). A job is for work that finishes.";
pub const HEAVY_IN_SHELL: &str = "Refused: builds and dev servers do not run in the shell tool. Use `job` start for a build (then `job` status with wait), or `preview` with recipe next for a running app.";

/// Seconds of the longest `sleep` in a command, if any.
fn longest_sleep(command: &str) -> Option<f64> {
    let words: Vec<&str> = command
        .split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')'))
        .filter(|w| !w.is_empty())
        .collect();
    words
        .windows(2)
        .filter(|w| w[0] == "sleep" || w[0].ends_with("/sleep"))
        .filter_map(|w| {
            let arg = w[1];
            let (number, unit) = match arg.find(|c: char| !(c.is_ascii_digit() || c == '.')) {
                Some(i) => (&arg[..i], &arg[i..]),
                None => (arg, ""),
            };
            let n: f64 = number.parse().ok()?;
            Some(match unit {
                "" | "s" => n,
                "m" => n * 60.0,
                "h" => n * 3600.0,
                _ => return None,
            })
        })
        .reduce(f64::max)
}

/// Whether a command waits by sleeping: one long sleep, or a loop that sleeps between checks.
pub fn sleep_polls(command: &str) -> bool {
    let Some(longest) = longest_sleep(command) else { return false };
    let looped = ["while ", "until ", "for "].iter().any(|w| command.contains(w));
    longest >= POLL_SLEEP_SECONDS || (looped && longest >= 2.0)
}

/// Whether a command deletes the Next.js build folder or its cache.
pub fn wipes_build_cache(command: &str) -> bool {
    command.split(['&', ';', '|', '\n']).any(|segment| {
        let words: Vec<&str> = segment.split_whitespace().collect();
        let Some(rm) = words.iter().position(|w| *w == "rm" || w.ends_with("/rm")) else { return false };
        words[rm + 1..].iter().any(|w| {
            let path = w.trim_matches(['"', '\'']).trim_end_matches('/');
            path == ".next" || path.ends_with("/.next") || path.ends_with(".next/cache") || path.ends_with("/.next/*") || path == ".next/*"
        })
    })
}

/// Whether a command is a full build: the kind that takes minutes and most of the CPUs.
pub fn heavy(command: &str) -> bool {
    let c = command.to_lowercase();
    ["next build", "run build", "pnpm build", "yarn build", "vite build", "turbo build", "turbo run build", "tsc -b", "tsc --build", "webpack", "cargo build"]
        .iter()
        .any(|w| c.contains(w))
}

/// Whether a command starts a long-running app server.
pub fn server(command: &str) -> bool {
    let c = command.to_lowercase();
    ["next dev", "next start", "npm run dev", "npm start", "npm run start", "pnpm dev", "yarn dev", "vite preview"]
        .iter()
        .any(|w| c.contains(w))
}

/// Why a shell command is refused, if it is.
pub fn shell_refusal(command: &str) -> Option<&'static str> {
    if wipes_build_cache(command) {
        Some(CACHE_WIPE)
    } else if sleep_polls(command) {
        Some(SLEEP_POLL)
    } else if heavy(command) || server(command) {
        Some(HEAVY_IN_SHELL)
    } else {
        None
    }
}

/// Why a background job is refused, if it is.
pub fn job_refusal(command: &str) -> Option<&'static str> {
    if wipes_build_cache(command) {
        Some(CACHE_WIPE)
    } else if sleep_polls(command) {
        Some(SLEEP_POLL)
    } else if server(command) {
        Some(SERVER_JOB)
    } else {
        None
    }
}

/// The job's command with limits for heavy builds: low priority, two CPUs, a memory ceiling for
/// Node and no telemetry. Other commands run as given.
pub fn limited(command: &str) -> String {
    if !heavy(command) {
        return command.to_string();
    }
    format!(
        "export NEXT_TELEMETRY_DISABLED=1 UV_THREADPOOL_SIZE=2 NODE_OPTIONS=\"${{NODE_OPTIONS:---max-old-space-size=2048}}\"\nif command -v taskset >/dev/null 2>&1; then exec nice -n 10 taskset -c {BUILD_CPUS} sh -c {q}; else exec nice -n 10 sh -c {q}; fi",
        q = quoted(command)
    )
}

fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The heavy build job running per bot computer, at most one.
static HEAVY_JOBS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

pub fn running_heavy(bot: &str) -> Option<String> {
    HEAVY_JOBS.lock().unwrap().as_ref().and_then(|m| m.get(bot).cloned())
}
pub fn set_heavy(bot: &str, id: Option<&str>) {
    let mut jobs = HEAVY_JOBS.lock().unwrap();
    let map = jobs.get_or_insert_with(HashMap::new);
    match id {
        Some(id) => map.insert(bot.to_string(), id.to_string()),
        None => map.remove(bot),
    };
}
pub fn one_build_at_a_time(id: &str) -> String {
    format!("Refused: build job {id} is still running and only one heavy build runs at a time on this computer. Wait for it with `job` status, id {id}, wait 600, and work on something else meanwhile.")
}

/// Time from the first preview attempt to a page on screen before UI proof is given up.
pub fn ui_deadline() -> std::time::Duration {
    let minutes = std::env::var("ZEV_UI_DEADLINE_MINUTES").ok().and_then(|m| m.trim().parse::<u64>().ok()).filter(|m| *m > 0).unwrap_or(10);
    std::time::Duration::from_secs(minutes * 60)
}
pub const PR_FIRST: &str = "Refused for now: commit, push and open the pull request first (coding-workflow steps 10 and 11), then prove the UI. The PR keeps the work safe if the preview takes long; add the screenshots to the PR afterwards.";
pub const UI_DEADLINE_NOTE: &str = "The preview has not shown the page within 10 minutes. Stop UI work now: no more builds, servers or preview attempts. Finish with your final report: the PR link, the tests that passed, and \"UI not verified\" with the exact reason (the last error).";
pub const UI_DEADLINE_PASSED: &str = "Refused: the 10-minute limit for UI proof has passed. Write the final report now with the PR link and \"UI not verified\" with the reason.";

/// Run 309 spent 75 minutes on builds and previews after the code was done, without a commit.
/// The order is now: commit, push and pull request; then at most ten minutes to show the page.
#[derive(Default)]
pub struct UiProof {
    started: Option<std::time::Instant>,
    shown: bool,
    noted: bool,
}

impl UiProof {
    fn expired(&self, now: std::time::Instant) -> bool {
        !self.shown && self.started.is_some_and(|s| now.duration_since(s) >= ui_deadline())
    }

    /// Why a call is refused before it runs, if it is.
    pub fn before(&mut self, name: &str, args: &serde_json::Value, facts: &crate::facts::RunFacts, now: std::time::Instant) -> Option<&'static str> {
        let preview_work = match name {
            "preview" => args["operation"] != "stop",
            "job" => args["operation"] == "start" && args["command"].as_str().is_some_and(|c| heavy(c) || server(c)),
            "browser" => args["url"].as_str().is_some_and(|u| u.contains(crate::egress::PREVIEW_DOMAIN)),
            _ => false,
        };
        if !preview_work {
            return None;
        }
        if self.expired(now) {
            return Some(UI_DEADLINE_PASSED);
        }
        if name == "preview" {
            if facts.working_copy.is_some() && !facts.changed.is_empty() && facts.pull_request.is_none() {
                return Some(PR_FIRST);
            }
            self.started.get_or_insert(now);
        }
        None
    }

    /// Notes a finished call: a ready preview or a screenshot after one counts as shown.
    pub fn after(&mut self, name: &str, result: &serde_json::Value) {
        if result.get("error").is_some() || self.started.is_none() {
            return;
        }
        if (name == "preview" && result["ready"] == true) || (name == "browser" && result["image"].is_string()) {
            self.shown = true;
        }
    }

    /// The note to stop UI work, once, when the deadline passes without a page on screen.
    pub fn nudge(&mut self, now: std::time::Instant) -> Option<&'static str> {
        if self.noted || !self.expired(now) {
            return None;
        }
        self.noted = true;
        Some(UI_DEADLINE_NOTE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_polls_of_run_309_are_refused_and_short_pauses_are_not() {
        for c in [
            "sleep 60; tail -n 30 /tmp/build.log",
            "sleep 45 && curl -s localhost:3101 | head",
            "while ! curl -s localhost:3100 >/dev/null; do sleep 5; done",
            "for i in $(seq 1 30); do sleep 10; grep -q Ready /tmp/next.log && break; done",
            "sleep 2m",
        ] {
            assert!(sleep_polls(c), "{c}");
            assert_eq!(shell_refusal(c), Some(SLEEP_POLL), "{c}");
        }
        for c in ["sleep 3 && curl -s localhost:3100", "git status", "echo sleepy 100", "cat /tmp/next.log"] {
            assert!(!sleep_polls(c), "{c}");
        }
    }

    #[test]
    fn the_next_cache_stays() {
        for c in ["cd dashboard && rm -rf .next && npx next build", "rm -rf /outputs/work/Acme/dashboard/.next/", "rm -rf .next/cache", "rm -r ./dashboard/.next"] {
            assert!(wipes_build_cache(c), "{c}");
            assert_eq!(shell_refusal(c), Some(CACHE_WIPE), "{c}");
            assert_eq!(job_refusal(c), Some(CACHE_WIPE), "{c}");
        }
        for c in ["rm -rf /tmp/zev-preview", "ls .next", "rm -f /tmp/next.log"] {
            assert!(!wipes_build_cache(c), "{c}");
        }
    }

    #[test]
    fn builds_and_servers_go_to_jobs_and_previews() {
        assert_eq!(shell_refusal("cd dashboard && NODE_OPTIONS=--max-old-space-size=1536 npx next build"), Some(HEAVY_IN_SHELL));
        assert_eq!(shell_refusal("nohup npx next start -p 3100 >/tmp/next.log 2>&1 &"), Some(HEAVY_IN_SHELL));
        assert_eq!(shell_refusal("npx tsc --noEmit -p dashboard"), None);
        assert_eq!(job_refusal("npx next build"), None);
        assert_eq!(job_refusal("cd dashboard && npx next start -p 3100"), Some(SERVER_JOB));
        let limited = limited("npx next build");
        assert!(limited.contains("taskset -c 0,1") && limited.contains("nice -n 10") && limited.contains("max-old-space-size=2048"), "{limited}");
        assert_eq!(super::limited("npx tsc --noEmit"), "npx tsc --noEmit");
    }

    #[test]
    fn one_heavy_build_per_computer() {
        set_heavy("bot-a", Some("j1"));
        assert_eq!(running_heavy("bot-a").as_deref(), Some("j1"));
        assert_eq!(running_heavy("bot-b"), None);
        set_heavy("bot-a", None);
        assert_eq!(running_heavy("bot-a"), None);
    }

    #[test]
    fn ui_proof_comes_after_the_pull_request_and_gives_up_after_ten_minutes() {
        use serde_json::json;
        let t0 = std::time::Instant::now();
        let mut facts = crate::facts::RunFacts::default();
        facts.record("repo", &json!({"operation":"checkout","repository":"acme-inc/Acme"}), &json!({"workingCopy":"/outputs/work/Acme"}));
        facts.record("edit", &json!({"operation":"replace","path":"/outputs/work/Acme/dashboard/src/Zev.tsx"}), &json!({"replaced":"x"}));
        let mut ui = UiProof::default();
        let preview = json!({"recipe":"next","cwd":"/outputs/work/Acme/dashboard"});
        assert_eq!(ui.before("preview", &preview, &facts, t0), Some(PR_FIRST));
        assert_eq!(ui.before("edit", &json!({}), &facts, t0), None);
        facts.record("github", &json!({"method":"POST","path":"/repos/acme-inc/Acme/pulls"}), &json!({"html_url":"https://github.com/acme-inc/Acme/pull/80"}));
        assert_eq!(ui.before("preview", &preview, &facts, t0), None);
        ui.after("preview", &json!({"ready":false,"error":"timed out"}));
        let later = t0 + ui_deadline();
        assert_eq!(ui.nudge(t0 + std::time::Duration::from_secs(60)), None);
        assert_eq!(ui.nudge(later), Some(UI_DEADLINE_NOTE));
        assert_eq!(ui.nudge(later), None, "said once");
        assert_eq!(ui.before("job", &json!({"operation":"start","command":"npx next build"}), &facts, later), Some(UI_DEADLINE_PASSED));
        assert_eq!(ui.before("job", &json!({"operation":"start","command":"npx tsc --noEmit"}), &facts, later), None);
        assert_eq!(ui.before("browser", &json!({"operation":"open","url":"http://p1.zev-preview.invalid/"}), &facts, later), Some(UI_DEADLINE_PASSED));
        let mut shown = UiProof::default();
        assert_eq!(shown.before("preview", &preview, &facts, t0), None);
        shown.after("preview", &json!({"ready":true,"url":"http://p1.zev-preview.invalid/"}));
        assert_eq!(shown.nudge(later), None, "a page on screen keeps the matrix going");
    }
}
