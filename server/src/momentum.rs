//! Keeps long runs moving from investigation to action: stall detection that steers the model
//! once when it only inspects or repeats itself, and which of the run's words become lasting
//! chat messages.
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashSet},
    time::{Duration, Instant},
};

/// Repeated updates or identical calls before the run is steered.
const REPEATS: usize = 3;
/// Successful calls after which a run that has not planned yet is told to.
const PLAN_AFTER_CALLS: usize = 20;
/// Single reads in a row, after the plan and without a change, before reads carry a warning.
/// Batched reads (several files or ranges in one call) do not count.
const READ_BUDGET: usize = 8;
/// Past this many times the budget, a read made before without a change since is refused: a real
/// loop. A read of something new always runs, however long the work takes.
const HARD_FACTOR: usize = 2;
/// Time after the plan without any change before the run is steered; twice as long while the
/// active step is investigation.
const STALL: Duration = Duration::from_secs(6 * 60);
/// Rounds that must also pass before a time-based steer, so a few slow model calls are not a stall.
const STALL_ROUNDS: usize = 4;
/// The same while the plan's active step is investigation or no file has been changed yet:
/// finding the root cause needs reading, and refusing it only wastes rounds.
const INVESTIGATION_READ_BUDGET: usize = 30;
/// After the budget, this many more reads are allowed when each one batches several files.
const BATCH_GRACE: usize = 2;
/// Least time between milestone messages posted to the chat while a run works.
const MILESTONE_GAP: Duration = Duration::from_secs(8 * 60);

pub const STEER: &str = "No file has changed for several minutes since your plan. Do not restate the root cause. Mark the plan step you are on and make the next change now in this same reply (edit with check), or run the test that decides it. Use what you already found (the summary and the run facts list what you read); re-read only the exact line ranges you will change. Ask the owner only if something essential is unknown.";
pub const READS_USED: &str = "Read refused: you made this exact read before and nothing has changed since, so its result is already above. Make the change you have the evidence for, run a test or build, or read something you have not seen.";
pub const READS_WARNING: &str = "Many single reads in a row without a change. Batch the remaining reads into one edit view with paths and line ranges (or use outline and symbol), then make the change.";
/// The stall steer for a run with no code work (browser, Gmail, Search Console, research):
/// "no file has changed" means nothing there, and the usual cause is doing more than was asked.
pub const FINISH: &str = "Several minutes have passed without a new result. Re-read the owner's request: if what they asked for is already done (for example they are signed in, or the one thing they asked about is answered), reply now in one or two lines and finish; offer further checks instead of doing them unasked. Otherwise take the one next step that reaches their outcome, and use snapshot (not repeated screenshots and scrolling) to read pages.";
pub const PLAN_NOW: &str = "You have made many tool calls without a plan. Stop investigating now. Post your plan with the plan tool, with the root cause or approach you found, and start the first step in this same reply. Do not re-read files you have already read.";

/// The words of an update's first sentence, to spot the same update said again.
fn gist(text: &str) -> BTreeSet<String> {
    let first = text
        .split(['.', '!', '?', '\n'])
        .find(|s| s.chars().any(char::is_alphanumeric))
        .unwrap_or("");
    first
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Whether most words of the shorter gist are in the other.
fn similar(a: &BTreeSet<String>, b: &BTreeSet<String>) -> bool {
    let shorter = a.len().min(b.len());
    shorter > 0 && a.intersection(b).count() * 5 >= shorter * 3
}

/// What an `update` call is for. Only a status stays off the chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Shown on the live activity line only.
    Status,
    /// A verified result worth a message; paced and never repeated.
    Milestone,
    /// Work cannot go on without the owner.
    Blocker,
    /// The answer to a question the owner asked during the run.
    Answer,
}

impl Kind {
    pub fn parse(kind: Option<&str>) -> Result<Self, String> {
        match kind.unwrap_or("status") {
            "status" => Ok(Self::Status),
            "milestone" => Ok(Self::Milestone),
            "blocker" => Ok(Self::Blocker),
            "answer" => Ok(Self::Answer),
            _ => Err("kind must be status, milestone, blocker or answer".into()),
        }
    }
}

/// Decides which of the run's words become lasting chat messages. Free text written beside
/// tool calls is narration: only the first one, the acknowledgement, is posted, and later ones
/// go to the live activity line. Mid-run messages come from the `update` tool: blockers and
/// answers always, milestones at most every `MILESTONE_GAP` and never twice.
#[derive(Default)]
pub struct Updates {
    acknowledged: bool,
    last_milestone: Option<Instant>,
    posted: Vec<BTreeSet<String>>,
}

impl Updates {
    /// Text written beside tool calls: whether it is the acknowledgement to post.
    pub fn narration(&mut self) -> bool {
        !std::mem::replace(&mut self.acknowledged, true)
    }

    /// Whether an `update` of this kind is posted to the chat.
    pub fn post(&mut self, kind: Kind, text: &str, now: Instant) -> bool {
        let post = match kind {
            Kind::Status => false,
            Kind::Blocker | Kind::Answer => true,
            Kind::Milestone => {
                let gist = gist(text);
                let fresh = !self.posted.iter().any(|p| similar(p, &gist));
                let spaced = self
                    .last_milestone
                    .is_none_or(|last| now.duration_since(last) >= MILESTONE_GAP);
                if fresh && spaced {
                    self.last_milestone = Some(now);
                    self.posted.push(gist);
                }
                fresh && spaced
            }
        };
        self.acknowledged |= post;
        post
    }
}

#[derive(Default)]
pub struct Momentum {
    idle_rounds: usize,
    repeats: usize,
    advanced: bool,
    calls: HashSet<String>,
    succeeded: usize,
    planned: bool,
    told_to_plan: bool,
    reads: usize,
    /// Reads made since the last change or summary.
    seen: HashSet<String>,
    changed: bool,
    investigating: bool,
    /// When the plan was posted or the last change made.
    last_change: Option<Instant>,
    /// The run works on code or files (shell, edits, repositories), not only browses or reads mail.
    coding: bool,
    /// `FINISH` steers since the page last changed, and since the plan last moved on.
    same_page: usize,
    same_step: usize,
}

/// Steers that changed nothing before a run without code work is stopped with a report.
const SAME_PAGE_LIMIT: usize = 8;
const SAME_STEP_LIMIT: usize = 24;

impl Momentum {
    /// A browser action brought up a new view.
    pub fn page_moved(&mut self) {
        self.same_page = 0;
    }

    /// The plan went on to another step.
    pub fn plan_moved(&mut self) {
        self.same_page = 0;
        self.same_step = 0;
    }

    /// The run was told again and again to finish or change course and nothing came of it: a bot
    /// once scrolled one page for 55 minutes. Stopping with a report beats going round in circles.
    pub fn going_nowhere(&self) -> bool {
        self.same_page >= SAME_PAGE_LIMIT || self.same_step >= SAME_STEP_LIMIT
    }

    /// A plan from before a stop or restart is still on the card, so the run is not unplanned.
    pub fn resume_plan(&mut self) {
        self.planned = true;
    }

    /// After a summary folded earlier steps: what was read is gone from the context, so reading
    /// it again is not stalling or repeating.
    pub fn after_summary(&mut self) {
        self.reads = 0;
        self.repeats = 0;
        self.idle_rounds = 0;
        self.seen.clear();
        self.calls.clear();
    }

    /// The run waits for a job that is still going: time without a change is no stall then.
    pub fn waiting(&mut self) {
        self.waiting_at(Instant::now());
    }

    fn waiting_at(&mut self, now: Instant) {
        self.repeats = 0;
        self.idle_rounds = 0;
        self.last_change = self.last_change.map(|_| now);
    }

    /// Whether the plan's active step is investigation (finding the cause, reading the code).
    pub fn set_investigating(&mut self, investigating: bool) {
        self.investigating = investigating;
    }

    fn read_budget(&self) -> usize {
        if self.investigating || !self.changed {
            INVESTIGATION_READ_BUDGET
        } else {
            READ_BUDGET
        }
    }

    /// The model's text for this round.
    /// A call that ran without error. Only the first plan is progress; after it, only changes are.
    pub fn call(&mut self, name: &str, args: &Value) {
        self.call_at(name, args, Instant::now());
    }

    /// `call` at a given time, for replays.
    pub fn call_at(&mut self, name: &str, args: &Value, now: Instant) {
        self.succeeded += 1;
        self.coding |= coding(name, args);
        let key = format!("{name}:{args}");
        if changes(name, args) {
            self.seen.clear();
        } else if reads(name, args) {
            self.seen.insert(key.clone());
        }
        let first = self.calls.insert(key);
        let progress = if name == "plan" {
            !std::mem::replace(&mut self.planned, true)
        } else {
            changes(name, args)
        };
        if changes(name, args) || name == "plan" {
            self.last_change = Some(now);
        }
        if changes(name, args) {
            self.reads = 0;
            self.changed = true;
        } else if self.planned && reads(name, args) && !batched(name, args) {
            self.reads += 1;
        }
        if progress {
            self.advanced = true;
        } else if !first {
            self.repeats += 1;
        }
    }

    /// Why a call must not run: after the plan, a read repeated word for word stops at
    /// `HARD_FACTOR` times the read budget; a batched read gets a little more.
    pub fn refusal(&self, name: &str, args: &Value) -> Option<&'static str> {
        let hard = self.read_budget() * HARD_FACTOR;
        let over = if batched(name, args) {
            self.reads >= hard + BATCH_GRACE
        } else {
            self.reads >= hard
        };
        (self.planned && over && reads(name, args) && self.seen.contains(&format!("{name}:{args}"))).then_some(READS_USED)
    }

    /// A soft warning added to a read's result once the read budget is spent: the read still runs.
    pub fn warning(&self, name: &str, args: &Value) -> Option<&'static str> {
        (self.planned && reads(name, args) && !batched(name, args) && self.reads >= self.read_budget())
            .then_some(READS_WARNING)
    }

    /// Ends a round: the instruction to add when the run has stalled or still has no plan.
    pub fn nudge(&mut self) -> Option<&'static str> {
        self.nudge_at(Instant::now())
    }

    /// Ends a round at `now`. A stall is time without a change after the plan (and at least
    /// `STALL_ROUNDS` rounds), or the same exact call repeated: not similar narration.
    pub fn nudge_at(&mut self, now: Instant) -> Option<&'static str> {
        if std::mem::take(&mut self.advanced) {
            self.idle_rounds = 0;
            self.repeats = 0;
        } else {
            self.idle_rounds += 1;
            let stall = if self.investigating { STALL * 2 } else { STALL };
            let stalled = self.planned
                && self.idle_rounds >= STALL_ROUNDS
                && self.last_change.is_some_and(|t| now.duration_since(t) >= stall);
            if stalled || self.repeats >= REPEATS {
                self.idle_rounds = 0;
                self.repeats = 0;
                self.last_change = Some(now);
                if self.coding {
                    self.plan_moved();
                    return Some(STEER);
                }
                self.same_page += 1;
                self.same_step += 1;
                return Some(FINISH);
            }
        }
        if !self.planned && !self.told_to_plan && self.succeeded >= PLAN_AFTER_CALLS {
            self.told_to_plan = true;
            return Some(PLAN_NOW);
        }
        None
    }
}

/// Whether a sandbox command changes files or runs a build, test or tool, rather than only
/// reading. Quoted text (search patterns, echoed labels) is ignored; unknown commands are reads.
fn shell_changes(command: &str) -> bool {
    let mut plain = String::new();
    let mut quote = None;
    for c in command.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                plain.push(' ');
            }
            None => plain.push(c),
        }
    }
    let writes_file = plain.match_indices('>').any(|(i, _)| {
        let target = plain[i + 1..].trim_start_matches(['>', '|']).trim_start();
        !target.is_empty() && !target.starts_with("/dev/null") && !target.starts_with('&')
    });
    writes_file
        || plain.split(['&', '|', ';', '\n', '(', ')']).any(|segment| {
            let words: Vec<&str> = segment.split_whitespace().collect();
            let Some(first) = words.first() else {
                return false;
            };
            let command = first.rsplit('/').next().unwrap_or(first);
            match command {
                "sed" | "perl" => words
                    .iter()
                    .any(|w| w.starts_with("-i") || w.starts_with("-pi")),
                "git" => words.iter().skip(1).any(|w| {
                    matches!(
                        *w,
                        "add"
                            | "commit"
                            | "checkout"
                            | "switch"
                            | "apply"
                            | "am"
                            | "merge"
                            | "rebase"
                            | "cherry-pick"
                            | "restore"
                            | "stash"
                            | "bundle"
                            | "clone"
                    )
                }),
                "tee" | "patch" | "mv" | "cp" | "rm" | "mkdir" | "touch" | "ln" | "npm"
                | "pnpm" | "yarn" | "npx" | "bun" | "node" | "deno" | "cargo" | "go" | "make"
                | "python" | "python3" | "pytest" | "pip" | "tsc" | "jest" | "vitest"
                | "eslint" | "prettier" | "playwright" | "docker" | "curl" => true,
                _ => false,
            }
        })
}

/// Whether a call is code or file work, as opposed to browsing, mail or other app actions.
fn coding(name: &str, args: &Value) -> bool {
    matches!(name, "shell" | "edit" | "repo" | "code_map" | "review" | "github" | "preview" | "job" | "gpu" | "server_shell")
        || (name == "file" && args["operation"] != "read")
}

/// Whether a read covers several files or ranges in one call.
pub(crate) fn batched(name: &str, args: &Value) -> bool {
    match name {
        "edit" => args["paths"].as_array().is_some_and(|p| p.len() > 1),
        "shell" => args["command"].as_str().is_some_and(|c| {
            c.split(['\n', ';', '&', '|'])
                .filter(|segment| {
                    let first = segment.split_whitespace().next().unwrap_or("");
                    matches!(first, "cat" | "sed" | "head" | "tail" | "nl" | "awk" | "grep" | "rg")
                })
                .count()
                > 1
        }),
        _ => false,
    }
}

/// Whether a call only reads code or files.
pub(crate) fn reads(name: &str, args: &Value) -> bool {
    match name {
        "shell" => args["command"].as_str().is_some_and(|c| !shell_changes(c)),
        "file" => args["operation"] == "read",
        "edit" => crate::edit::reads(args),
        _ => false,
    }
}

/// Whether a call changes, builds, tests or publishes something, rather than only inspecting.
pub(crate) fn changes(name: &str, args: &Value) -> bool {
    let operation = args["operation"].as_str().unwrap_or("");
    match name {
        "review" | "share" | "report" => true,
        "edit" => !matches!(operation, "view" | "search" | "outline"),
        "shell" => args["command"].as_str().is_some_and(shell_changes),
        "server_shell" => args["command"]
            .as_str()
            .is_some_and(|c| !crate::server_guard::review(c).read_only),
        "file" => operation != "read",
        "repo" => operation == "push",
        "github" => args["method"] != "GET",
        "browser" => matches!(
            operation,
            "click" | "type" | "press" | "upload" | "download"
        ),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(path: &str) -> Value {
        json!({"command": format!("sed -n '1,80p' {path}")})
    }

    fn planned() -> Momentum {
        let mut m = Momentum::default();
        m.call("plan", &json!({"steps":[{"step":"Fix"}]}));
        assert_eq!(m.nudge(), None);
        m
    }

    #[test]
    fn minutes_without_a_change_after_the_plan_steer_once() {
        let mut m = planned();
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        for i in 0..20u64 {
            m.call("shell", &read(&format!("file{i}.ts")));
            assert_eq!(m.nudge_at(at(i * 15)), None, "fast rounds within {STALL:?} are not a stall ({i})");
        }
        m.call("shell", &read("late.ts"));
        assert_eq!(m.nudge_at(at(STALL.as_secs() + 1)), Some(STEER));
        m.call("shell", &read("another.ts"));
        assert_eq!(m.nudge_at(at(STALL.as_secs() + 30)), None, "the timer restarts after a steer");
        assert!(!STEER.contains("Do not re-read files you have already read"));
    }

    #[test]
    fn slow_rounds_alone_are_not_a_stall_and_investigation_gets_longer() {
        let mut m = planned();
        let start = Instant::now();
        for i in 0..STALL_ROUNDS as u64 - 1 {
            m.call("shell", &read(&format!("{i}.ts")));
            assert_eq!(m.nudge_at(start + STALL * 3), None, "too few rounds");
        }
        let mut m = planned();
        m.set_investigating(true);
        for i in 0..10u64 {
            m.call("shell", &read(&format!("{i}.ts")));
            assert_eq!(m.nudge_at(start + STALL + Duration::from_secs(i)), None);
        }
        assert_eq!(m.nudge_at(start + STALL * 2 + Duration::from_secs(1)), Some(STEER));
    }

    #[test]
    fn the_same_exact_call_repeated_is_a_loop_but_similar_narration_is_not() {
        let mut m = planned();
        m.call("shell", &read("Zev.tsx"));
        for _ in 0..REPEATS {
            m.call("shell", &read("Zev.tsx"));
        }
        assert_eq!(m.nudge(), Some(STEER));
        let mut m = planned();
        for i in 0..6 {
            m.call("shell", &read(&format!("{i}.ts")));
            assert_eq!(m.nudge(), None, "different reads, no time passed");
        }
    }

    #[test]
    fn a_browser_only_run_is_told_to_finish_not_to_change_files() {
        // Run 389: "log in to Search Console" was done at once, then the bot kept browsing for
        // reports nobody asked for while being told "No file has changed".
        let mut m = planned();
        let start = Instant::now();
        for i in 0..STALL_ROUNDS as u64 + 2 {
            m.call("browser", &json!({"operation":"open","url":format!("https://search.google.com/{i}")}));
            assert_eq!(m.nudge_at(start + Duration::from_secs(i)), None);
        }
        let nudge = m.nudge_at(start + STALL + Duration::from_secs(60));
        assert_eq!(nudge, Some(FINISH));
        assert!(!FINISH.contains("file has changed"));
    }

    #[test]
    fn no_plan_after_many_calls_is_nudged_once() {
        let mut m = Momentum::default();
        for i in 0..PLAN_AFTER_CALLS - 1 {
            m.call(
                "shell",
                &json!({"command": format!("git commit -m step{i}")}),
            );
            assert_eq!(m.nudge(), None);
        }
        m.call("shell", &read("a.ts"));
        assert_eq!(m.nudge(), Some(PLAN_NOW));
        m.call("shell", &read("b.ts"));
        assert_eq!(m.nudge(), None);
    }

    #[test]
    fn changes_are_progress_and_reset_the_clock() {
        let mut m = planned();
        let start = Instant::now();
        for i in 0..10u64 {
            m.call("shell", &read(&format!("{i}.ts")));
            m.nudge_at(start + Duration::from_secs(i));
        }
        m.call("shell", &json!({"command":"cd /tmp/app && npm test"}));
        assert_eq!(m.nudge_at(start + STALL * 3), None, "a test run is progress");
        assert!(changes("file", &json!({"operation":"write"})));
        assert!(!changes("file", &json!({"operation":"read"})));
        assert!(!changes("github", &json!({"method":"GET"})));
        assert!(!changes("edit", &json!({"operation":"outline","path":"/tmp/a.ts"})));
        assert!(reads("edit", &json!({"operation":"outline","path":"/tmp/a.ts"})));
    }

    #[test]
    fn after_the_plan_single_reads_warn_and_only_a_repeated_one_is_refused() {
        let mut m = Momentum::default();
        for i in 0..READ_BUDGET * HARD_FACTOR + 3 {
            assert_eq!(m.refusal("shell", &read("a.ts")), None, "no plan yet ({i})");
            m.call("shell", &read(&format!("{i}.ts")));
        }
        let mut m = planned();
        m.call("edit", &json!({"operation":"replace","path":"/tmp/app/first.ts"}));
        for i in 0..READ_BUDGET {
            assert_eq!(m.warning("shell", &read("a.ts")), None, "read {i}");
            m.call("shell", &read(&format!("{i}.ts")));
        }
        assert_eq!(m.warning("shell", &read("a.ts")), Some(READS_WARNING), "soft warning first");
        assert_eq!(m.refusal("shell", &read("a.ts")), None, "the read still runs");
        for i in 0..READ_BUDGET * (HARD_FACTOR - 1) {
            m.call("shell", &read(&format!("more{i}.ts")));
        }
        let view = json!({"operation":"view","path":"/tmp/app/a.ts"});
        assert_eq!(m.refusal("shell", &read("1.ts")), Some(READS_USED), "read before, nothing changed");
        assert_eq!(m.refusal("shell", &read("a.ts")), None, "something new is always readable");
        assert_eq!(m.refusal("edit", &view), None);
        assert_eq!(m.refusal("shell", &json!({"command":"npx tsc --noEmit"})), None);
        m.call("edit", &json!({"operation":"replace","path":"/tmp/app/a.ts"}));
        assert_eq!(m.refusal("shell", &read("1.ts")), None, "a change restores the budget");
    }

    #[test]
    fn batched_reads_do_not_count_and_a_summary_resets_the_budget() {
        let mut m = planned();
        m.call("edit", &json!({"operation":"replace","path":"/tmp/a/x.ts"}));
        let batch = json!({"operation":"view","paths":["/tmp/a/x.ts","/tmp/a/y.ts"]});
        assert!(batched("edit", &batch));
        assert!(batched("shell", &json!({"command":"sed -n 1,40p a.ts; sed -n 9,20p b.ts"})));
        assert!(!batched("shell", &read("a.ts")));
        for _ in 0..READ_BUDGET * 5 {
            m.call("edit", &batch);
        }
        assert_eq!(m.warning("shell", &read("a.ts")), None, "batched reads are not counted");
        for i in 0..READ_BUDGET * HARD_FACTOR {
            m.call("shell", &read(&format!("{i}.ts")));
        }
        assert_eq!(m.refusal("shell", &read("1.ts")), Some(READS_USED));
        assert_eq!(m.refusal("edit", &batch), None, "a batched read gets grace");
        m.after_summary();
        assert_eq!(m.refusal("shell", &read("1.ts")), None, "the summary removed what was read");
        assert_eq!(m.warning("shell", &read("a.ts")), None);
        // Before the first change the investigation budget applies.
        let mut m = planned();
        for i in 0..INVESTIGATION_READ_BUDGET {
            m.call("shell", &read(&format!("{i}.ts")));
        }
        assert_eq!(m.warning("shell", &read("a.ts")), Some(READS_WARNING));
        assert_eq!(m.refusal("shell", &read("a.ts")), None);
    }

    #[test]
    fn reads_from_a_live_run_are_not_changes() {
        for read in [
            r#"cd /tmp/Acme && grep -rn "unfinishedReply\|replyAfterTools\|questions" api/src/lib/zev/worker.ts"#,
            r#"cd /tmp/Acme && cat api/src/lib/zev/errors.ts; echo "=== events.ts ==="; cat api/src/lib/zev/events.ts"#,
            "cd /tmp/Acme && cat dashboard/src/components/zev/ZevStage.tsx | sed -n '60,214p'",
            "cd /tmp/Acme && find . -path ./node_modules -prune -o -type d -name \"*ev*\" -print 2>/dev/null | head",
            "cd /tmp/Acme && git log --oneline -5 -- dashboard/src/components/zev/ZevQuestions.tsx",
        ] {
            assert!(!shell_changes(read), "{read}");
        }
        for change in [
            "cd /tmp/Acme && git checkout -b fix/sidebar",
            "sed -i 's/a/b/' src/x.ts",
            "cat > src/new.ts <<'EOF'",
            "cd dashboard && npx tsc --noEmit",
        ] {
            assert!(shell_changes(change), "{change}");
        }
    }

    #[test]
    fn only_the_acknowledgement_of_free_text_is_posted() {
        let mut updates = Updates::default();
        assert!(updates.narration());
        assert!(!updates.narration());
        assert!(!updates.narration());
    }

    #[test]
    fn updates_post_blockers_and_answers_and_pace_milestones() {
        let start = Instant::now();
        let at = |minutes: u64| start + Duration::from_secs(minutes * 60);
        let mut updates = Updates::default();
        assert!(!updates.post(Kind::Status, "Ab turn.ts mein themes capture karta hoon.", start));
        assert!(updates.post(Kind::Milestone, "Root cause mil gaya: reply save nahi hota.", start));
        assert!(!updates.post(Kind::Milestone, "Tests pass ho gaye.", at(3)), "too soon");
        assert!(updates.post(Kind::Blocker, "Build ke liye memory kam hai.", at(4)));
        assert!(updates.post(Kind::Answer, "Abhi step 3 par hoon.", at(5)));
        assert!(
            !updates.post(Kind::Milestone, "Root cause mil gaya: reply save nahi hota tha.", at(20)),
            "repeat"
        );
        assert!(updates.post(Kind::Milestone, "Fix aur tests ho gaye, PR khol raha hoon.", at(20)));
        assert!(!updates.narration(), "a posted update counts as the acknowledgement");
        assert_eq!(Kind::parse(None), Ok(Kind::Status));
        assert!(Kind::parse(Some("chatter")).is_err());
    }

    #[test]
    fn a_browser_run_that_circles_one_page_is_stopped() {
        let mut m = Momentum::default();
        let now = Instant::now();
        m.call_at("plan", &json!({"steps": ["a"]}), now);
        m.nudge_at(now);
        let mut rounds = 0;
        while !m.going_nowhere() {
            m.call_at("browser", &json!({"operation": "scroll", "direction": "down"}), now);
            m.call_at("browser", &json!({"operation": "screenshot"}), now);
            m.nudge_at(now);
            rounds += 1;
            assert!(rounds < 60, "a loop must end");
        }
        assert!(rounds > 10, "a few repeats are normal work: {rounds}");
        // The same steps with a page that keeps changing carry on.
        let mut m = Momentum::default();
        for _ in 0..40 {
            m.call_at("browser", &json!({"operation": "scroll", "direction": "down"}), now);
            m.call_at("browser", &json!({"operation": "click", "ref": "e1"}), now);
            m.page_moved();
            m.nudge_at(now);
        }
        assert!(!m.going_nowhere());
    }

    #[test]
    fn waiting_for_a_job_is_not_a_stall() {
        let (mut m, t) = (Momentum::default(), Instant::now());
        m.call_at("plan", &json!({"steps":["a"]}), t);
        m.nudge_at(t);
        let status = json!({"operation":"status","id":"g1"});
        for i in 1..40 {
            let now = t + Duration::from_secs(60 * i);
            m.call_at("gpu", &status, now);
            m.waiting_at(now);
            assert_eq!(m.nudge_at(now), None, "minute {i}");
        }
    }
}
