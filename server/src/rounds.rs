//! More actions per model round. Every round costs seconds of model time while a tool call
//! costs almost none, so a response that makes one action when it could make three wastes two
//! rounds. Bookkeeping (plan, update) is not an action. Some single actions are naturally
//! alone because their result decides what comes next (a commit, push, pull request, merge,
//! deploy, a wait for a job, a browser step); those never count against the run. After two
//! avoidable single-action rounds in a row the model is reminded once to batch.
use serde_json::Value;

/// Avoidable single-action rounds in a row before the reminder.
pub const LONE_ROUNDS: usize = 2;
pub const NUDGE: &str = "Your last two responses each made a single action. In this response, put every independent read, edit, search and check you can already decide together (about three actions): reads run side by side, edits and checks run in order, and all of it costs one round.";

pub const BROWSER_NUDGE: &str = "Your last browser steps took one response each. Add then (snapshot or screenshot) to an open, click, scroll or wait instead of looking at the page in a separate call, and send steps you are already sure of together in one response.";

/// Calls that only keep the run's own notes.
pub fn bookkeeping(name: &str) -> bool {
    matches!(name, "plan" | "update")
}

/// Whether a lone call is naturally alone: its result decides the next step, it waits, or it
/// changes shared state in an order that matters.
pub fn serial(name: &str, args: &Value) -> bool {
    let command = args["command"].as_str().unwrap_or("");
    match name {
        "server_shell" | "github" | "review" | "investigate" | "ask_bot" | "preview"
        | "request_login" | "login_continue" | "vault_signup" | "handoff" | "database" | "content" | "repo" => true,
        // A step that acts on the page decides the next one; only looking at it does not need a round.
        "browser" => !matches!(args["operation"].as_str(), Some("snapshot" | "screenshot" | "scroll" | "wait")),
        "job" => args["operation"] == "status" && args["wait"].as_u64().unwrap_or(0) > 0,
        "shell" => ["git commit", "git push", "git cherry-pick", "git bundle", "git merge", "git rebase", "gh pr", "git switch", "git checkout -b"]
            .iter()
            .any(|k| command.contains(k)),
        _ => false,
    }
}

/// Reminders back off (2, 4, 8 single rounds) while the model keeps making one action, so a
/// stretch of genuinely one-at-a-time work is not drowned in notes; a batched round resets it.
#[derive(Debug, Default)]
pub struct Batching {
    lone: usize,
    need: usize,
}

impl Batching {
    /// Called once per round with the calls the model proposed; returns the reminder when due.
    pub fn after_round<'a>(&mut self, calls: impl IntoIterator<Item = (&'a str, &'a Value)>) -> Option<&'static str> {
        let actions: Vec<(&str, &Value)> = calls.into_iter().filter(|(name, _)| !bookkeeping(name)).collect();
        if self.need == 0 {
            self.need = LONE_ROUNDS;
        }
        if actions.len() == 1 && !serial(actions[0].0, actions[0].1) {
            self.lone += 1;
        } else {
            if actions.len() > 1 {
                self.need = LONE_ROUNDS;
            }
            self.lone = 0;
        }
        if self.lone >= self.need {
            self.lone = 0;
            self.need = (self.need * 2).min(8);
            return Some(if actions[0].0 == "browser" { BROWSER_NUDGE } else { NUDGE });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// One replayed call from the fixture ("tool:hint") as a name and arguments.
    fn call(entry: &str) -> (String, Value) {
        let (name, hint) = entry.split_once(':').unwrap_or((entry, ""));
        let hint = hint.replace('_', " ");
        let args = match name {
            "shell" | "server_shell" => json!({"command": hint}),
            "job" if hint.contains("wait") => json!({"operation":"status","wait":600}),
            "job" => json!({"operation":"start","command":hint}),
            "edit" => json!({"operation": hint}),
            "github" => json!({"method": hint}),
            "repo" => json!({"operation": hint}),
            _ => json!({}),
        };
        (name.to_string(), args)
    }

    fn replay(run: &str) -> (usize, usize, Vec<usize>) {
        let text = include_str!("rounds_replay.txt");
        let rounds: Vec<Vec<(String, Value)>> = text
            .split("## run ")
            .find(|part| part.starts_with(run))
            .unwrap()
            .lines()
            .skip(1)
            .map(|l| if l == "-" { vec![] } else { l.split(',').map(call).collect() })
            .collect();
        let mut batching = Batching::default();
        let mut nudges = Vec::new();
        let mut serial_rounds = 0;
        for (i, calls) in rounds.iter().enumerate() {
            let actions: Vec<_> = calls.iter().filter(|(n, _)| !bookkeeping(n)).collect();
            if actions.len() == 1 && serial(&actions[0].0, &actions[0].1) {
                serial_rounds += 1;
            }
            if batching.after_round(calls.iter().map(|(n, a)| (n.as_str(), a))).is_some() {
                nudges.push(i);
            }
        }
        (rounds.len(), serial_rounds, nudges)
    }

    #[test]
    fn looking_at_a_page_in_rounds_of_its_own_is_reminded() {
        let mut b = Batching::default();
        let (scroll, shot, click) = (json!({"operation":"scroll"}), json!({"operation":"screenshot"}), json!({"operation":"click"}));
        assert_eq!(b.after_round([("browser", &scroll)]), None);
        assert_eq!(b.after_round([("browser", &shot)]), Some(BROWSER_NUDGE));
        assert_eq!(b.after_round([("browser", &click)]), None);
        assert_eq!(b.after_round([("browser", &click)]), None, "acting step by step is fine");
    }

    #[test]
    fn lone_avoidable_actions_get_one_reminder_and_serial_steps_none() {
        let mut b = Batching::default();
        let view = json!({"operation":"view"});
        assert_eq!(b.after_round([("edit", &view)]), None);
        assert_eq!(b.after_round([("plan", &json!({})), ("edit", &view)]), Some(NUDGE), "plan is not an action");
        assert_eq!(b.after_round([("edit", &view)]), None, "the count starts again");
        let commit = json!({"command":"git commit -am fix"});
        assert_eq!(b.after_round([("shell", &commit)]), None);
        assert_eq!(b.after_round([("edit", &view)]), None, "a commit in between resets it");
        assert_eq!(b.after_round([("edit", &view), ("edit", &json!({"operation":"replace"}))]), None);
        for (name, args) in [
            ("server_shell", json!({"command":"sudo site-deploy"})),
            ("github", json!({"method":"PUT"})),
            ("job", json!({"operation":"status","wait":600})),
            ("shell", json!({"command":"git push -u origin fix/a"})),
            ("browser", json!({})),
        ] {
            assert!(serial(name, &args), "{name} {args}");
        }
        assert!(!serial("job", &json!({"operation":"status"})));
        assert!(!serial("shell", &json!({"command":"grep -n x a.ts"})));
    }

    #[test]
    fn replayed_runs_are_reminded_in_edit_stretches_not_in_commit_pr_merge_deploy() {
        // Run 359: the cherry-pick, bundle, push, PR, merge and deploy rounds (26-33) are naturally serial.
        let (rounds, serial_rounds, nudges) = replay("359");
        assert_eq!(rounds, 40);
        assert!(serial_rounds >= 7, "{serial_rounds}");
        assert!(!nudges.is_empty() && nudges.iter().all(|&i| !(26..=33).contains(&i)), "{nudges:?}");
        // The single-view/single-replace stretch at rounds 11-19 is where Zev lost rounds.
        assert!(nudges.iter().any(|&i| (11..=19).contains(&i)), "{nudges:?}");
        // Never more than one reminder per two rounds, and few overall: quality is not drowned in notes.
        for run in ["309", "348", "359"] {
            let (rounds, _, nudges) = replay(run);
            assert!(nudges.windows(2).all(|w| w[1] - w[0] >= LONE_ROUNDS), "{run}: {nudges:?}");
            assert!(nudges.len() * 4 <= rounds, "{run}: {} reminders in {rounds} rounds", nudges.len());
        }
    }
}
