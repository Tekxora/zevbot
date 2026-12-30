//! Keeps a code investigation on the code. Runs drift when they chase live data, env files or
//! the server for a bug the repository can explain, or keep reading without converging. This
//! guard refuses the first live-data call of a code task once, with the cheaper path, and
//! injects a self-check when an investigation runs long, repeats reads or goes live.
use serde_json::Value;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// An investigation window: past either limit without a change, the run gets a self-check.
const WINDOW_CALLS: usize = 25;
const WINDOW_TIME: Duration = Duration::from_secs(8 * 60);
/// Reading the same code this many times is a sign the findings were not used.
const SAME_READ: usize = 3;
/// Least calls between two self-checks.
const CHECK_GAP: usize = 6;

pub const LIVE_FIRST: &str = "Not run: this is a code task. Server, database and env-file access cost the owner approvals and rarely explain a code bug. First trace the code from the component that shows the symptom to its data source: the condition that decides whether it renders, the status or field it compares, and where that value is set (edit search, then one batched view). If the code really cannot answer, call this again and say in reason which code you checked.";

pub fn self_check(why: &str) -> String {
    format!("SELF-CHECK ({why}). Before your next call, in a few lines: 1) restate the bug as the owner sees it; 2) the file:line evidence that points to the path you are on; 3) the cheapest code path you have not checked yet between the component that shows the symptom and its data (render conditions, status values, the fields it reads), and check that next with one search or batched view. Live data, env files and server access come last for a code bug; drop any hypothesis without code evidence.")
}

/// Calls that reach live data, secrets or the host instead of the repository.
pub fn live(name: &str, args: &Value) -> bool {
    match name {
        "database" => true,
        // A proven host read, such as a search for finished videos, is not a live-data detour.
        // A database query still is, even when the guard can prove it only reads.
        "server_shell" => args["command"].as_str().is_none_or(host_live),
        "shell" => args["command"].as_str().is_some_and(|c| {
            let c = c.to_lowercase();
            ["mysql ", "psql ", "mongo ", "redis-cli", "/.env", " .env", "printenv", "prismaclient"]
                .iter()
                .any(|w| c.contains(w))
        }),
        _ => false,
    }
}

fn host_live(command: &str) -> bool {
    if !crate::server_guard::review(command).read_only {
        return true;
    }
    let low = command.to_lowercase();
    ["mysql", "mariadb", "psql", "mongo", "redis-cli"].iter().any(|w| low.contains(w))
}

/// What identifies a read, to spot the same code read again.
fn read_key(name: &str, args: &Value) -> Option<String> {
    match name {
        "edit" if args["operation"] == "view" => Some(match args["paths"].as_array() {
            Some(paths) => format!("views:{}", Value::Array(paths.clone())),
            None => format!("view:{}:{}:{}", args["path"], args["start"], args["end"]),
        }),
        "shell" => args["command"].as_str().map(|c| format!("shell:{}", c.trim())),
        _ => None,
    }
}

#[derive(Default)]
pub struct Drift {
    code_task: bool,
    changed: bool,
    window: Option<(Instant, usize)>,
    since_check: usize,
    warned_live: bool,
    reads: HashMap<String, usize>,
}

impl Drift {
    /// Before a call runs: the refusal for the first live-data call of a code task.
    /// Deploys and checks after the fix are not investigation and are never held back.
    pub fn before(&mut self, name: &str, args: &Value, investigating: bool) -> Option<&'static str> {
        if self.code_task && (investigating || !self.changed) && !self.warned_live && live(name, args) {
            self.warned_live = true;
            return Some(LIVE_FIRST);
        }
        None
    }

    /// After a call ran: a self-check to add when the investigation drifts.
    pub fn after(&mut self, name: &str, args: &Value, investigating: bool, now: Instant) -> Option<String> {
        let touches_code = (name == "repo" && args["operation"] == "checkout")
            || args["path"].as_str().is_some_and(|p| p.starts_with("/outputs/work"))
            || args["command"].as_str().is_some_and(|c| c.contains("/outputs/work"));
        self.code_task |= touches_code;
        if crate::momentum::changes(name, args) && name != "review" {
            self.changed = true;
            self.window = None;
            self.reads.clear();
            return None;
        }
        if !self.code_task || (self.changed && !investigating) {
            return None;
        }
        self.since_check += 1;
        let (start, calls) = self.window.get_or_insert((now, 0));
        *calls += 1;
        let why = if live(name, args) {
            Some("you went to live data or the server during a code investigation".to_string())
        } else if *calls >= WINDOW_CALLS || now.duration_since(*start) >= WINDOW_TIME {
            Some(format!(
                "{} calls and {} minutes of investigation without a change",
                calls,
                now.duration_since(*start).as_secs() / 60
            ))
        } else {
            read_key(name, args).and_then(|key| {
                let seen = self.reads.entry(key).or_insert(0);
                *seen += 1;
                (*seen >= SAME_READ).then(|| "you read the same code again".to_string())
            })
        }?;
        if self.since_check < CHECK_GAP {
            return None;
        }
        self.since_check = 0;
        self.window = Some((now, 0));
        self.reads.retain(|_, n| *n < SAME_READ);
        Some(self_check(&why))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn live_data_is_refused_once_in_a_code_task_and_never_before_one() {
        let mut d = Drift::default();
        let db = json!({"query":"SELECT 1"});
        assert_eq!(d.before("database", &db, true), None, "not a code task yet");
        d.after("repo", &json!({"operation":"checkout","repository":"o/app"}), false, Instant::now());
        assert_eq!(d.before("server_shell", &json!({"command":"cat /srv/app/.env"}), true), Some(LIVE_FIRST));
        assert_eq!(d.before("server_shell", &json!({"command":"cat /srv/app/.env"}), true), None, "a second ask runs");
        let mut changed = Drift::default();
        changed.after("edit", &json!({"operation":"replace","path":"/outputs/work/app/a.ts"}), false, Instant::now());
        assert_eq!(changed.before("server_shell", &json!({"command":"run deploy"}), false), None, "after the fix: no hold");
        assert_eq!(changed.before("database", &db, true), Some(LIVE_FIRST), "back in investigation");
        assert!(live("shell", &json!({"command":"mysql -e 'select 1'"})));
        assert!(!live("shell", &json!({"command":"grep -rn status src"})));
        assert!(!live("server_shell", &json!({"command":"grep -rn status src"})));
        assert!(!live("server_shell", &json!({"command":"find /home/site/outputs -name '*.mp4'"})));
        assert!(live("server_shell", &json!({"command":"cat /srv/app/.env"})));
        assert!(live("server_shell", &json!({"command":"mysql -e 'SELECT 1'"})));
        let mut reads = Drift::default();
        reads.after("repo", &json!({"operation":"checkout","repository":"o/app"}), false, Instant::now());
        assert_eq!(reads.before("server_shell", &json!({"command":"find /home/site/outputs -name '*.mp4'"}), true), None, "a proven read is not a live-data detour");
    }

    #[test]
    fn a_long_investigation_gets_a_self_check_and_a_change_ends_it() {
        let mut d = Drift::default();
        let t = Instant::now();
        let read = |i: usize| json!({"operation":"view","path":format!("/outputs/work/app/f{i}.ts")});
        let fired: Vec<usize> = (0..60).filter(|&i| d.after("edit", &read(i), true, t).is_some()).collect();
        assert_eq!(fired, vec![24, 49]);
        let mut d = Drift::default();
        assert!(d.after("edit", &read(0), true, t).is_none());
        assert!(d.after("edit", &read(1), true, t + WINDOW_TIME).is_none(), "spaced checks");
        for i in 2..5 {
            assert!(d.after("edit", &read(i), true, t + WINDOW_TIME).is_none());
        }
        assert!(d.after("edit", &read(5), true, t + WINDOW_TIME).unwrap().starts_with("SELF-CHECK"));
        d.after("edit", &json!({"operation":"replace","path":"/outputs/work/app/a.ts"}), true, t);
        assert!((0..30).all(|i| d.after("edit", &read(i), false, t + WINDOW_TIME * 3).is_none()), "work, not investigation");
    }

    /// The recorded run spent half an hour on live data and env files for a bug in a render
    /// condition. Replayed through the guard, it is steered back to the code early and at
    /// every live-data detour.
    #[test]
    fn replay_of_a_drifting_run_is_steered_back_to_the_code() {
        let t0 = Instant::now();
        let mut d = Drift::default();
        let (mut checks, mut refused) = (Vec::new(), Vec::new());
        for (i, line) in include_str!("drift_replay.txt").lines().filter(|l| !l.starts_with('#')).enumerate() {
            let mut parts = line.split(' ');
            let (at, kind, file) = (parts.next().unwrap().parse::<u64>().unwrap(), parts.next().unwrap(), parts.next().unwrap());
            let path = format!("/outputs/work/app/{file}");
            let (name, args) = match kind {
                "edit-view" => ("edit", json!({"operation":"view","path":path})),
                "edit-change" => ("edit", json!({"operation":"replace","path":path})),
                "shell-read" => ("shell", json!({"command":format!("cd /outputs/work/app && grep -n x{i} src")})),
                "shell-run" => ("shell", json!({"command":"cd /outputs/work/app && npx tsc --noEmit"})),
                "shell-git" => ("shell", json!({"command":"cd /outputs/work/app && git checkout -b fix"})),
                "server_shell" => ("server_shell", json!({"command":"mysql -e 'SELECT 1'"})),
                "database" => ("database", json!({"query":"SELECT 1"})),
                "repo" => ("repo", json!({"operation":"checkout","repository":"o/app"})),
                other => (other, json!({})),
            };
            if d.before(name, &args, true).is_some() {
                refused.push(at);
                continue;
            }
            if d.after(name, &args, true, t0 + Duration::from_secs(at)).is_some() {
                checks.push(at);
            }
        }
        let live = [508, 706, 1031, 2133, 2163];
        assert_eq!(refused, vec![508], "the first live-data call waits for code evidence");
        println!("replay: self-checks at {checks:?}, refused {refused:?}");
        let near = |at: &u64| checks.iter().chain(&refused).any(|c| c <= at && at - c <= 60);
        assert!(live.iter().all(near), "every live-data detour meets a check: {checks:?}");
        assert_eq!(checks.first(), Some(&324), "the first self-check comes within 25 calls");
        let stretches: Vec<u64> = checks.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(stretches.iter().all(|gap| *gap <= 1200), "{checks:?}");
    }
}
