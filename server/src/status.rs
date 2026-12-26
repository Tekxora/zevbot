//! The owner's "kitna hua?" while a run works: answered at once from the run's facts (what is
//! done), the plan (what is left) and the elapsed time (an estimate), never from the model's
//! narration or the plan's own "done" marks.
use crate::facts::{Deploy, RunFacts, file_name};
use crate::hostjobs::Progress;
use serde_json::Value;

/// Short progress questions in Roman Urdu.
const URDU: &[&str] = &[
    "jitna rahta", "kitna hua", "kitna ho", "kitna kaam", "kitna reh", "kitna rah", "kitni der", "kitna time",
    "kitna waqt", "kitna wakt", "kahan tak", "kahan pohanch", "kahan pahunch", "kab tak", "kya chal raha",
    "kya ho raha", "kia chal raha", "update do", "update dein", "kya scene",
];
/// Short progress questions in English.
const ENGLISH: &[&str] = &["status", "progress", "how far", "how much is done", "how long", "how is it going", "how's it going", "eta"];

fn words(text: &str) -> String {
    let s: String = text.to_lowercase().chars().map(|c| if c.is_alphanumeric() || c == '\'' { c } else { ' ' }).collect();
    format!(" {} ", s.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn matches(text: &str, phrases: &[&str]) -> bool {
    let padded = words(text);
    phrases.iter().any(|p| padded.contains(&words(p)))
}

/// Whether a short message asks how far the work is.
pub fn is_question(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty() && t.chars().count() <= 80 && (t == "/status" || matches(t, URDU) || matches(t, ENGLISH))
}

/// Common Roman Urdu words that are not English words too.
const URDU_WORDS: &[&str] = &[
    "hai", "hain", "hun", "hoon", "nahi", "nahin", "karo", "karna", "karke", "kardo", "karein", "raha", "rahi", "rahe", "gaya", "gayi", "kya", "kyun", "kaise",
    "kahan", "kitna", "kitni", "mujhe", "mera", "meri", "tum", "aap", "isko", "usko", "yeh", "woh", "abhi", "phir", "theek", "acha", "kaam", "banao", "bana do",
    "kar do", "batao", "likho", "bhejo", "chahiye", "ruko", "jari", "aur",
];

/// Whether the owner wrote this in Urdu, in Roman letters or in its own script.
pub fn urdu(text: &str) -> bool {
    text.chars().any(|c| matches!(c, '\u{0600}'..='\u{06FF}' | '\u{0900}'..='\u{097F}')) || matches(text, URDU) || matches(text, URDU_WORDS)
}

/// Fixed messages are in English unless the owner writes Urdu.
pub fn english(text: &str) -> bool {
    !urdu(text)
}

impl crate::runner::App {
    /// The language of fixed messages to this owner: Urdu when their last messages here used it.
    pub fn in_english(&self, bot_id: &str) -> bool {
        !self.db.messages(bot_id, 40).iter().filter(|m| m.role == "user").rev().take(8).any(|m| urdu(&m.text))
    }
}

/// Minutes, rounded to 5 (to 15 past an hour), between 5 and 240: a long task says so honestly.
fn rounded(minutes: f64) -> u64 {
    let m = minutes.clamp(3.0, 240.0);
    let step = if m > 60.0 { 15.0 } else { 5.0 };
    (((m / step).round() * step) as u64).max(5)
}

/// The local clock time `minutes` from now, as the owner reads it ("3:40 PM").
pub fn clock_after(minutes: u64) -> String {
    (chrono::Local::now() + chrono::Duration::minutes(minutes as i64)).format("%-I:%M %p").to_string()
}

/// The estimate of minutes left: from the plan's pace when there is one, else from the phase.
pub fn eta_minutes(plan: Option<&Value>, facts: &RunFacts, elapsed_secs: u64) -> u64 {
    let elapsed = elapsed_secs as f64 / 60.0;
    if let Some(steps) = plan.and_then(|p| p["steps"].as_array()).filter(|s| !s.is_empty()) {
        let count = |s: &str| steps.iter().filter(|x| x["status"] == s).count() as f64;
        let (done, active, pending) = (count("done"), count("active"), count("pending"));
        let done_units = (done + 0.5 * active).max(0.5);
        let left_units = pending + 0.5 * active;
        if left_units == 0.0 {
            return 5;
        }
        return rounded(elapsed / done_units * left_units);
    }
    let phase = if facts.pull_request.is_some() {
        3.0
    } else if !facts.checks.is_empty() {
        8.0
    } else if facts.edits > 0 {
        15.0
    } else {
        20.0
    };
    rounded(phase)
}

fn titles(steps: &[Value], status: &[&str]) -> Vec<String> {
    steps
        .iter()
        .filter(|s| status.iter().any(|st| s["status"] == *st))
        .filter_map(|s| s["title"].as_str().map(str::to_string))
        .collect()
}

fn list(items: &[String], max: usize) -> String {
    let mut shown: Vec<String> = items.iter().take(max).cloned().collect();
    if items.len() > max {
        shown.push(format!("+{}", items.len() - max));
    }
    shown.join(", ")
}

/// What the run has really finished, from events the runtime saw (files changed, checks and
/// their exit codes, commits, a push, the pull request), never from plan step titles: a plan
/// step the model marked done is a claim, not evidence.
fn finished(facts: &RunFacts, en: bool) -> Vec<String> {
    let mut done = Vec::new();
    let files: Vec<String> = facts.changed.iter().map(|p| file_name(p).to_string()).collect();
    if !files.is_empty() {
        done.push(if en { format!("{} file(s) changed ({})", files.len(), list(&files, 3)) } else { format!("{} {} theek ({})", files.len(), if files.len() == 1 { "file" } else { "files" }, list(&files, 3)) });
    }
    if let Some(check) = facts.checks.last() {
        done.push(match (check.passed, en) {
            (Some(true), false) => "test/check pass".to_string(),
            (Some(false), false) => "aakhri test/check fail, theek kar raha hoon".to_string(),
            (Some(true), true) => "last check passed".to_string(),
            (Some(false), true) => "last check failed, fixing it".to_string(),
            (None, _) => if en { "check ran".into() } else { "check chala".into() },
        });
    }
    if facts.commits > 0 {
        done.push(if en { format!("{} commit(s)", facts.commits) } else { format!("{} commit", facts.commits) });
    } else if facts.pushed || facts.pull_request.is_some() {
        done.push("commit".into());
    }
    if facts.pushed && facts.pull_request.is_none() {
        done.push(if en { "branch pushed".into() } else { "branch push".into() });
    }
    if let Some(pr) = &facts.pull_request {
        done.push(match (facts.merged, en) {
            (true, true) => format!("PR {pr} merged"),
            (true, false) => format!("PR {pr} merge ho gaya"),
            (false, _) => format!("PR {pr}"),
        });
    }
    match (facts.deploy, en) {
        (Some(Deploy::Live), true) => done.push(if facts.healthy { "deploy live, health ok".into() } else { "deploy live".into() }),
        (Some(Deploy::Live), false) => done.push(if facts.healthy { "deploy live, health theek".into() } else { "deploy live".into() }),
        (Some(Deploy::Failed), true) => done.push("deploy FAILED, looking into it".into()),
        (Some(Deploy::Failed), false) => done.push("deploy fail hua, wajah dekh raha hoon".into()),
        _ => {}
    }
    done
}

/// Milestone words in a plan step title and whether the run's facts show each one reached.
fn covered(title: &str, facts: &RunFacts, deploying: bool) -> bool {
    let t = title.to_lowercase();
    let tokens: Vec<&str> = t.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let has = |words: &[&str]| words.iter().any(|w| if w.contains(' ') { t.contains(w) } else { tokens.contains(w) });
    let pr = facts.pull_request.is_some();
    let checks = [
        (has(&["commit", "commits"]), facts.commits > 0 || facts.pushed || pr),
        (has(&["push"]), facts.pushed || pr),
        (has(&["pr", "pull request"]), pr),
        (has(&["merge", "merged"]), facts.merged),
        (has(&["deploy", "deploye", "deployment", "release"]), facts.deploy == Some(Deploy::Live) || deploying),
    ];
    let named: Vec<bool> = checks.iter().filter(|(named, _)| *named).map(|(_, reached)| *reached).collect();
    !named.is_empty() && named.iter().all(|r| *r)
}

/// The running host jobs, one line: a deploy with its current step and time so far.
fn running_line(jobs: &[Progress], en: bool) -> Option<String> {
    let parts: Vec<String> = jobs
        .iter()
        .map(|j| {
            let minutes = j.elapsed / 60;
            let step = j.step.as_deref().map(|s| s.split([':', '(']).next().unwrap_or(s).trim().to_string()).filter(|s| !s.is_empty());
            match (j.deploy, en, step) {
                (true, true, Some(step)) => format!("Website deploy running, now at \"{step}\" ({minutes} min so far)"),
                (true, true, None) => format!("Website deploy running ({minutes} min so far)"),
                (true, false, Some(step)) => format!("Website deploy chal raha hai, abhi \"{step}\" ({minutes} min se)"),
                (true, false, None) => format!("Website deploy chal raha hai ({minutes} min se)"),
                (false, true, _) => format!("{} running on the server ({minutes} min so far)", j.label),
                (false, false, _) => format!("server par {} chal raha hai ({minutes} min se)", j.label),
            }
        })
        .collect();
    (!parts.is_empty()).then(|| if en { format!("Now: {}.", parts.join("; ")) } else { format!("Abhi: {}.", parts.join("; ")) })
}

/// Live active step currently executing in the run (prevents stale browser fallback replies).
pub struct ActiveStep<'a> {
    pub tool: &'a str,
    pub elapsed_secs: Option<u64>,
    pub stage: &'a str,
    pub last_update: &'a str,
}

fn format_active_duration(secs: u64, en: bool) -> String {
    if secs >= 60 {
        let m = secs / 60;
        if en { format!("{m} min so far") } else { format!("{m} min se") }
    } else if secs >= 5 {
        if en { format!("{secs}s so far") } else { format!("{secs}s se") }
    } else {
        if en { "just started".into() } else { "abhi shuru hua".into() }
    }
}

fn active_step_line(active: &ActiveStep<'_>, en: bool) -> Option<String> {
    let tool = active.tool.trim();
    if tool.is_empty() {
        return None;
    }
    let desc = match tool {
        "video_assemble" => if en { "assembling/rendering the video" } else { "video assemble/render ho rahi hai" },
        "video_inspect" => if en { "running video QA inspection" } else { "video QA inspection chal rahi hai" },
        "report" => if en { "making the report" } else { "report bana raha hoon" },
        "record_screen" => if en { "recording screen footage" } else { "screen recording chal rahi hai" },
        "voiceover" | "voice_timings" => if en { "processing voiceover audio" } else { "voiceover audio process ho rahi hai" },
        "shell" => if en { "running a command" } else { "command chal rahi hai" },
        "browser" => if en { "working in the browser" } else { "browser par kaam chal raha hai" },
        "view_image" => if en { "inspecting screenshots/frames" } else { "screenshots/frames check ho rahe hain" },
        _ => {
            let st = active.stage.trim();
            if !st.is_empty() && st != "Thinking" && st != "Working" {
                st
            } else {
                tool
            }
        }
    };
    let timing = active
        .elapsed_secs
        .map(|s| format!(" ({})", format_active_duration(s, en)))
        .unwrap_or_default();
    Some(if en {
        format!("Now: {desc}{timing}.")
    } else {
        format!("Abhi: {desc}{timing}.")
    })
}

/// The reply: two or three short lines, in English or in Roman Urdu when the question was.
pub fn compose(question: &str, plan: Option<&Value>, facts: &RunFacts, elapsed_secs: u64, waiting: Option<&str>, jobs: &[Progress]) -> String {
    compose_with_live(question, plan, facts, elapsed_secs, waiting, jobs, None)
}

/// Same as compose, but also accepts the live currently-executing tool/step so a non-browser
/// step like video_assemble is never masked by a stale earlier browser action.
pub fn compose_with_live(
    question: &str,
    plan: Option<&Value>,
    facts: &RunFacts,
    elapsed_secs: u64,
    waiting: Option<&str>,
    jobs: &[Progress],
    active: Option<&ActiveStep<'_>>,
) -> String {
    let en = english(question);
    let steps = plan.and_then(|p| p["steps"].as_array()).cloned().unwrap_or_default();
    let done = finished(facts, en);
    let active_non_browser = active.is_some_and(|a| !a.tool.trim().is_empty() && a.tool.trim() != "browser");
    if !facts.browser_last.is_empty() && jobs.is_empty() && facts.edits == 0 && !active_non_browser {
        let mut parts = done;
        if facts.browser_uploads > 0 {
            let n = facts.browser_uploads;
            parts.push(if en { format!("Files selected for upload: {n}") } else { format!("Upload ke liye {n} file selections ho gayi hain") });
        }
        if facts.browser_edits > 0 {
            let n = facts.browser_edits;
            parts.push(if en { format!("Form actions: {n}") } else { format!("Form par {n} changes enter ki hain") });
        }
        if let Some(title) = waiting {
            parts.push(if en { format!("Waiting for you: {title}") } else { format!("Aap ka jawab chahiye: {title}") });
        } else {
            let op = &facts.browser_last;
            parts.push(match (facts.browser_failed, en) {
                (true, true) => format!("The last browser action failed ({op})"),
                (true, false) => format!("Browser ke aakhri step mein error aaya ({op})"),
                (false, true) => format!("Last browser action: {op}"),
                (false, false) => format!("Browser ka aakhri step: {op}"),
            });
            if let Some(current) = titles(&steps, &["active"]).first() {
                parts.push(if en { format!("Current goal: {current}") } else { format!("Abhi maqsad hai: {current}") });
            }
        }
        return parts.join(". ");
    }
    let deploying = jobs.iter().any(|j| j.deploy);
    // A plan step is a claim: one whose milestones the facts already show is not "left".
    let mut left: Vec<String> = titles(&steps, &["active", "pending"]).into_iter().filter(|t| !covered(t, facts, deploying)).collect();
    if left.is_empty() && steps.is_empty() {
        left.push(match (facts.edits > 0, facts.checks.is_empty(), en) {
            (false, _, false) => "root cause dhoondna, phir fix aur test".into(),
            (true, true, false) => "baqi fix, phir test aur PR".into(),
            (true, false, false) => "test pass karwana aur PR".into(),
            (false, _, true) => "finding the root cause, then fix and test".into(),
            (true, true, true) => "the rest of the fix, then tests and PR".into(),
            (true, false, true) => "getting tests green and the PR".into(),
        });
    }
    let minutes = elapsed_secs / 60;
    // While a deploy runs, the estimate is the deploy's own time left plus a minute to report.
    let eta = match jobs.iter().filter_map(|j| j.left).max() {
        Some(left) => (left + 60).div_ceil(60),
        None => eta_minutes(plan, facts, elapsed_secs),
    };
    let mut lines = Vec::new();
    if let Some(title) = waiting {
        lines.push(if en { format!("Waiting for your approval: {title}.") } else { format!("Aap ki approval ka intezar hai: {title}.") });
    }
    if done.is_empty() {
        lines.push(if en { format!("Working for {minutes} min; nothing finished yet.") } else { format!("{minutes} min se kaam chal raha hai; abhi koi hissa mukammal nahi hua.") });
    } else {
        lines.push(if en { format!("Done: {}.", list(&done, 6)) } else { format!("Ho gaya: {}.", list(&done, 6)) });
    }
    if let Some(line) = running_line(jobs, en) {
        lines.push(line);
    } else if let Some(line) = active.and_then(|a| active_step_line(a, en)) {
        lines.push(line);
    }
    if !left.is_empty() {
        lines.push(if en { format!("Left: {}.", list(&left, 4)) } else { format!("Baqi: {}.", list(&left, 4)) });
    }
    let by = clock_after(eta);
    lines.push(if en { format!("Estimate: ~{eta} min more, around {by} ({minutes} min so far).") } else { format!("Andaza: ~{eta} min aur, taqreeban {by} tak ({minutes} min ho gaye).") });
    lines.join("\n")
}

/// A narration line made safe for the owner: its first sentence, at most 140 characters, and
/// never tool markup.
pub fn first_sentence(text: &str) -> String {
    let clean = crate::dsml::strip(text);
    let flat = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let end = flat.find(['.', '!', '?', '\n']).map_or(flat.len(), |i| i + 1);
    let first: String = flat[..end].chars().take(140).collect();
    first.trim().to_string()
}

/// Compact hint from a tool call, used only to pick a live-line label.
pub fn tool_hint(name: &str, args: &Value) -> String {
    let n = name.to_lowercase();
    let op = args["operation"].as_str().unwrap_or("");
    if n.contains("planner") {
        let who = if op == "profile_add" || op == "profile_delete" {
            ["platform", "handle", "brand", "name"]
        } else {
            ["name", "brand", "handle", "platform"]
        }
        .iter()
        .find_map(|k| args[*k].as_str().filter(|s| !s.is_empty()))
        .unwrap_or("");
        return if who.is_empty() { op.to_string() } else { format!("{op}:{who}") };
    }
    if n.contains("browser") || n.contains("browse") {
        let url = args["url"].as_str().unwrap_or("");
        return if url.is_empty() { op.to_string() } else { format!("{op}:{url}") };
    }
    if !op.is_empty() {
        return op.to_string();
    }
    crate::adapters::describe(args)
}

fn friendly(name: &str) -> Option<String> {
    let t = name.trim().trim_start_matches('@');
    if t.is_empty() || t.chars().count() > 22 {
        return None;
    }
    if t.len() > 12 && t.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return None;
    }
    Some(t.to_string())
}

fn site_name(hint: &str) -> Option<&'static str> {
    let u = hint.to_lowercase();
    [
        ("instagram", "Instagram"),
        ("youtube", "YouTube"),
        ("facebook", "Facebook"),
        ("tiktok", "TikTok"),
        ("linkedin", "LinkedIn"),
        ("gmail", "Gmail"),
    ]
    .into_iter()
    .find(|(needle, _)| u.contains(needle))
    .map(|(_, label)| label)
}

fn with_name(verb: &str, name: Option<String>, fallback: &str) -> String {
    match name {
        Some(n) => format!("{verb} {n}"),
        None => fallback.to_string(),
    }
}

/// The live activity line: 2–4 words for the step running now. Never a sentence.
pub fn live_action(name: &str, hint: &str) -> String {
    let n = name.to_lowercase();
    let (op, rest) = hint.split_once(':').unwrap_or((hint, ""));
    let op = op.trim();
    let who = friendly(rest);
    match n.as_str() {
        "request_login" => return "Waiting for login".into(),
        "vault_use" => return "Filling saved login".into(),
        "vault_list" | "vault_find" => return "Checking saved logins".into(),
        "vault_save" => return "Saving to Vault".into(),
        "vault_signup" => return "Creating account".into(),
        "handoff" => return "Asking you to check".into(),
        "record_screen" => return "Recording screen".into(),
        "github" | "composio" => return "Using connected apps".into(),
        "database" => return "Checking database".into(),
        "memory" => return "Updating memory".into(),
        "plan" => return "Updating plan".into(),
        "update" => return "Working".into(),
        "review" => return "Reviewing changes".into(),
        "job" => return "Running background job".into(),
        "gpu" => return "Using the GPU".into(),
        "preview" => return "Opening preview".into(),
        "share" => return "Sending file".into(),
        "report" => return "Making the report".into(),
        "bookmark" => return "Opening bookmarks".into(),
        "ask_bot" => return "Asking teammate".into(),
        "investigate" => return "Investigating code".into(),
        "knowledge" => return "Reading skill".into(),
        "chat_history" => return "Checking earlier chat".into(),
        "code_map" => return "Reading code map".into(),
        _ => {}
    }
    if n.contains("planner") {
        return match op {
            "brand_delete" => with_name("Removing", who, "Deleting old brands"),
            "brand_add" => with_name("Adding", who, "Adding brand"),
            "brand_update" => "Updating planner".into(),
            "profile_add" => match site_name(rest).or(site_name(hint)) {
                Some(site) => format!("Adding {site}"),
                None => "Adding account".into(),
            },
            "profile_delete" => "Removing account".into(),
            "brands" | "list" | "stats_read" => "Checking planner".into(),
            "create" | "update" | "published" | "failed" | "stats_record" => "Updating planner".into(),
            _ => "Updating planner".into(),
        };
    }
    if n.contains("browser") || n.contains("browse") || n.contains("web") || n.contains("fetch") {
        if let Some(site) = site_name(hint) {
            return format!("Checking {site}");
        }
        return "Checking browser".into();
    }
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if has(&["bash", "shell", "command"]) {
        "Running commands".into()
    } else if has(&["read", "view"]) {
        "Reading files".into()
    } else if has(&["write", "edit", "patch", "file_change"]) {
        "Editing files".into()
    } else if has(&["search", "grep", "glob", "find"]) {
        "Searching files".into()
    } else if n.contains("gmail") || n.contains("mail") {
        "Checking Gmail".into()
    } else {
        "Working".into()
    }
}

/// True when text is a short action label, not assistant prose.
pub fn is_short_label(text: &str) -> bool {
    let s = text.trim();
    if s.is_empty() || s.chars().count() > 42 {
        return false;
    }
    if s.contains(['.', '!', '?', '\n']) {
        return false;
    }
    s.split_whitespace().count() <= 6
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn browser_progress_counts_only_successful_actions() {
        let mut facts = RunFacts::default();
        for op in ["upload", "type", "snapshot"] {
            facts.record("browser", &json!({"operation":op}), &json!({"done":true}));
        }
        facts.record("browser", &json!({"operation":"upload"}), &json!({"error":"failed"}));
        let text = compose("status", None, &facts, 720, None, &[]);
        assert!(text.contains("upload: 1") && text.contains("Form actions: 1") && text.contains("failed"), "{text}");
        assert!(!text.contains("Estimate") && !text.contains("nothing finished"));
    }

    #[test]
    fn progress_questions_are_recognised_and_orders_are_not() {
        for q in ["kitna hua", "Kitna hua?", "kahan tak pohanche", "status", "/status", "kitni der aur lagay gi", "how far along are you", "kya chal raha hai"] {
            assert!(is_question(q), "{q}");
        }
        for q in ["status page ka design badlo aur deploy karo, header bhi theek karo, footer bhi aur sab kuch", "theek hai", "estimate", "PR bana do", ""] {
            assert!(!is_question(q), "{q}");
        }
    }

    #[test]
    fn the_reply_of_run_303_says_done_left_and_eta_in_three_short_lines() {
        let plan = json!({"steps":[
            {"title":"Root cause","status":"done"},
            {"title":"turn.ts + zev.css fix","status":"active"},
            {"title":"Images/niche filter","status":"pending"},
            {"title":"Test + screenshots","status":"pending"},
            {"title":"PR","status":"pending"}]});
        let mut facts = RunFacts::default();
        for p in ["/w/dashboard/src/components/zev/zev.css", "/w/api/src/lib/zev/turn.ts", "/w/dashboard/src/components/zev/Zev.tsx"] {
            facts.record("edit", &json!({"operation":"replace","path":p}), &json!({"replaced":p}));
        }
        let reply = compose("kitna hua", Some(&plan), &facts, 24 * 60, None, &[]);
        let lines: Vec<&str> = reply.lines().collect();
        assert_eq!(lines.len(), 3, "{reply}");
        assert!(lines[0].starts_with("Ho gaya: 3 files theek (zev.css, turn.ts, Zev.tsx)"), "{reply}");
        assert!(lines[1].starts_with("Baqi: turn.ts + zev.css fix, Images/niche filter"), "{reply}");
        assert!(lines[2].starts_with("Andaza: ~"), "{reply}");
        assert!(reply.len() < 400, "short: {reply}");
        // 24 min for 1.5 steps: 16 min per step, 3.5 steps left -> 56 -> 55.
        assert_eq!(eta_minutes(Some(&plan), &facts, 24 * 60), 55);
    }

    #[test]
    fn plan_steps_marked_done_are_not_reported_as_done_without_the_event() {
        // Run 309: the plan said "Commit + typecheck" was done, but no commit had been made.
        let plan = json!({"steps":[
            {"title":"Root cause","status":"done"},
            {"title":"Commit + typecheck","status":"done"},
            {"title":"UI screenshots","status":"active"},
            {"title":"PR","status":"pending"}]});
        let mut facts = RunFacts::default();
        facts.record("edit", &json!({"operation":"replace","path":"/w/Zev.tsx"}), &json!({"replaced":"/w/Zev.tsx"}));
        facts.record("shell", &json!({"command":"git commit -am fix"}), &json!({"output":"Exit: 1\nnothing added to commit"}));
        let reply = compose("kitna hua", Some(&plan), &facts, 40 * 60, None, &[]);
        assert!(!reply.contains("Commit"), "{reply}");
        assert!(!reply.contains("commit"), "{reply}");
        assert!(reply.starts_with("Ho gaya: 1 file theek (Zev.tsx)"), "{reply}");
        facts.record("shell", &json!({"command":"git commit -am fix"}), &json!({"output":"Exit: 0\n"}));
        facts.record("shell", &json!({"command":"git push -u origin fix/a"}), &json!({"output":"Exit: 0\n"}));
        facts.job_finished("npx tsc --noEmit -p dashboard", Some(0));
        let reply = compose("kitna hua", Some(&plan), &facts, 40 * 60, None, &[]);
        assert!(reply.starts_with("Ho gaya: 1 file theek (Zev.tsx), test/check pass, 1 commit, branch push"), "{reply}");
        facts.record("github", &json!({"method":"POST","path":"/repos/o/r/pulls"}), &json!({"html_url":"https://github.com/o/r/pull/9"}));
        let reply = compose("status", Some(&plan), &facts, 40 * 60, None, &[]);
        assert!(reply.contains("1 commit(s), PR https://github.com/o/r/pull/9"), "{reply}");
        assert!(!reply.contains("branch pushed"), "{reply}");
    }

    #[test]
    fn run_359_status_during_the_deploy_comes_from_events_not_the_stale_plan_step() {
        // The plan was still on "Commit, push, PR" although the PR was merged at
        // 15:44:35 and site-deploy had been running for four minutes.
        let plan = json!({"steps":[
            {"title":"Root cause","status":"done"},
            {"title":"Pinned tab fix + test","status":"done"},
            {"title":"Commit, push, PR","status":"active"},
            {"title":"Zev capability research","status":"pending"},
            {"title":"Deploy","status":"pending"},
            {"title":"Report","status":"pending"}]});
        let mut facts = RunFacts::default();
        for p in ["/w/panel-tabs.ts", "/w/PanelTabs.tsx", "/w/test-panel-pinned-tab.ts"] {
            facts.record("edit", &json!({"operation":"replace","path":p}), &json!({"replaced":p}));
        }
        facts.record("shell", &json!({"command":"npx tsx scripts/test-panel-pinned-tab.ts"}), &json!({"output":"Exit: 0\nPASS"}));
        facts.record("shell", &json!({"command":"cd /w && git switch -c fix/panel-pinned-dashboard-tab origin/main && git cherry-pick 7bf9701b"}), &json!({"output":"Exit: 0\n"}));
        facts.record("repo", &json!({"operation":"push","repository":"acme-inc/Acme"}), &json!({"pushed":"fix/panel-pinned-dashboard-tab"}));
        facts.record("github", &json!({"method":"POST","path":"/repos/acme-inc/Acme/pulls"}), &json!({"status":201,"body":"{\"html_url\":\"https://github.com/acme-inc/Acme/pull/81\",\"number\":81}"}));
        facts.record("github", &json!({"method":"PUT","path":"/repos/acme-inc/Acme/pulls/81/merge"}), &json!({"status":200,"body":"{\"sha\":\"6139db3\",\"merged\":true}"}));
        facts.record("server_shell", &json!({"command":"sudo /usr/local/sbin/site-deploy"}), &json!({"id":"h1a2b3c4d","running":true,"background":true}));
        assert_eq!((facts.commits, facts.merged, facts.deploy), (1, true, Some(Deploy::Running)));
        let job = crate::hostjobs::Progress { label: "Website deploy".into(), deploy: true, step: Some("build dashboard".into()), elapsed: 245, left: Some(crate::hostjobs::deploy_left("build dashboard", Some(140), 245)) };
        let reply = compose("Kitna rahta hai yar", Some(&plan), &facts, 12 * 60 + 40, None, std::slice::from_ref(&job));
        let lines: Vec<&str> = reply.lines().collect();
        assert_eq!(lines.len(), 4, "{reply}");
        assert!(lines[0].contains("1 commit") && lines[0].contains("PR https://github.com/acme-inc/Acme/pull/81 merge ho gaya"), "{reply}");
        assert_eq!(lines[1], "Abhi: Website deploy chal raha hai, abhi \"build dashboard\" (4 min se).");
        assert_eq!(lines[2], "Baqi: Zev capability research, Report.", "{reply}");
        assert!(!reply.contains("Commit, push, PR") && !reply.contains("Baqi: Deploy"), "{reply}");
        assert!(lines[3].starts_with("Andaza: ~") && lines[3].contains("12 min ho gaye"), "{reply}");
        // English, after the deploy finished and the health check passed.
        facts.host_job_finished("sudo /usr/local/sbin/site-deploy", Some(0));
        facts.record("server_shell", &json!({"command":"curl -s https://app.acme.example/api/health"}), &json!({"output":"Exit: 0\n{\"ok\":true}"}));
        let after = compose("status", Some(&plan), &facts, 22 * 60, None, &[]);
        assert!(after.contains("PR https://github.com/acme-inc/Acme/pull/81 merged, deploy live, health ok"), "{after}");
        assert!(!after.contains("Now:") && after.contains("Left: Zev capability research, Report."), "{after}");
        // A failed deploy is said plainly.
        facts.host_job_finished("sudo site-deploy", Some(1));
        assert!(compose("kitna hua", Some(&plan), &facts, 22 * 60, None, &[]).contains("deploy fail hua"));
    }

    #[test]
    fn without_a_plan_the_phase_gives_the_estimate_and_english_gets_english() {
        let facts = RunFacts::default();
        let reply = compose("status", None, &facts, 3 * 60, Some("Merge PR #12?"), &[]);
        assert!(reply.starts_with("Waiting for your approval: Merge PR #12?"), "{reply}");
        assert!(reply.contains("Estimate: ~20 min"), "{reply}");
        assert_eq!(rounded(1.0), 5);
        assert_eq!(rounded(500.0), 240);
        assert_eq!(rounded(97.0), 90);
        let urdu = compose("kitna hua", None, &facts, 60, None, &[]);
        assert!(urdu.contains("Baqi: root cause dhoondna"), "{urdu}");
    }

    #[test]
    fn narration_never_reaches_the_owner_whole() {
        let long = "Root cause, evidence ke sath: 1. Themes card kabhi mount hi nahi hota — Zev.tsx:838-840 t.status === \"done\" maangta hai, magar worker task ko complete karta hai. 2. Doosra masla...";
        let s = first_sentence(long);
        assert!(s.chars().count() <= 140, "{s}");
        assert_eq!(first_sentence("Theek hai <｜DSML｜ calls> x"), "Theek hai");
    }

    #[test]
    fn live_line_is_a_short_action_never_a_sentence() {
        assert_eq!(live_action("planner", "brand_delete:Beacon"), "Removing Beacon");
        assert_eq!(live_action("planner", "brand_add:Dawn Bot"), "Adding Dawn Bot");
        assert_eq!(live_action("planner", "brand_delete"), "Deleting old brands");
        assert_eq!(live_action("planner", "brands"), "Checking planner");
        assert_eq!(live_action("browser", "open:https://instagram.com/dawnbot"), "Checking Instagram");
        assert_eq!(live_action("browser", "snapshot"), "Checking browser");
        assert_eq!(live_action("shell", "git status && echo done"), "Running commands");
        for label in [
            live_action("planner", "brand_add:Dawn Bot"),
            live_action("browser", "open:https://youtube.com/@dawnbot"),
            live_action("edit", "replace"),
        ] {
            assert!(is_short_label(&label), "{label}");
            assert!(label.split_whitespace().count() <= 4, "{label}");
        }
        assert!(!is_short_label("Brand add ho gaya. Ab Dawn Bot ke Instagram account ko check karta hoon"));
        assert!(!is_short_label("Ho gaya, Boss. Planner mein ab do brands hain"));
        let hint = tool_hint("planner", &json!({"operation":"brand_add","name":"Dawn Bot"}));
        assert_eq!(hint, "brand_add:Dawn Bot");
        assert_eq!(live_action("planner", &hint), "Adding Dawn Bot");
        let ig = tool_hint("planner", &json!({"operation":"profile_add","brand":"dawnbot","platform":"instagram","handle":"@dawnbot"}));
        assert_eq!(live_action("planner", &ig), "Adding Instagram");
    }

    #[test]
    fn active_non_browser_tool_overrides_stale_earlier_browser_step() {
        let mut facts = RunFacts::default();
        facts.record("browser", &json!({"operation":"tabs"}), &json!({"done":true}));
        let active = ActiveStep {
            tool: "video_assemble",
            elapsed_secs: Some(310),
            stage: "Running video_assemble",
            last_update: "Rendering v13 video",
        };
        let reply = compose_with_live("Kitna rahta hai?", None, &facts, 11 * 60, None, &[], Some(&active));
        assert!(reply.contains("video assemble/render ho rahi hai (5 min se)"), "{reply}");
        assert!(!reply.contains("Browser ka aakhri step"), "{reply}");
    }
}
