//! What a run has done so far, kept by the broker outside the model's context: the working
//! copy and branch, files read and changed, skills loaded, checks and their results, failures,
//! the pull request. It survives summaries (re-injected as one "Run facts" block), feeds the
//! summarizer, and answers the owner's "kitna hua" without a model call.
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const MAX_FAILURES: usize = 8;
const MAX_CHECKS: usize = 6;
const MAX_READS: usize = 60;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Check {
    pub command: String,
    pub passed: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deploy {
    Running,
    Live,
    Failed,
}

#[derive(Debug, Default, Clone)]
pub struct RunFacts {
    pub browser_uploads: usize,
    pub browser_edits: usize,
    pub browser_last: String,
    pub browser_failed: bool,
    pub repository: Option<String>,
    pub working_copy: Option<String>,
    pub branch: Option<String>,
    /// Files changed with edit replace or create, in order of first change.
    pub changed: Vec<String>,
    pub edits: usize,
    /// Files read, each with the line ranges seen ("all", "outline" or "a-b").
    pub reads: BTreeMap<String, BTreeSet<String>>,
    pub skills: BTreeSet<String>,
    pub checks: Vec<Check>,
    pub failures: Vec<String>,
    pub commits: usize,
    /// The branch was pushed to the remote (a `repo` push or `git push` that succeeded).
    pub pushed: bool,
    pub pull_request: Option<String>,
    /// The pull request was merged (a successful merge call or `gh pr merge`).
    pub merged: bool,
    /// The latest deploy and how it went.
    pub deploy: Option<Deploy>,
    /// A health check after the deploy answered ok.
    pub healthy: bool,
    pub summaries: usize,
    pub tools: usize,
}

fn short(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        flat
    } else {
        format!("{}…", flat.chars().take(max).collect::<String>())
    }
}

/// The file name of a path, for owner-facing lists.
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Whether a shell command runs a test, typecheck, lint or build.
pub fn is_check(command: &str) -> bool {
    let c = command.to_lowercase();
    [
        "tsc", "npm test", "npm run test", "npm run build", "npm run lint", "npm run typecheck",
        "npm run check", "pnpm test", "yarn test", "vitest", "jest", "pytest", "cargo test",
        "cargo build", "cargo check", "eslint", "playwright", "go test", "tsx scripts/test",
    ]
    .iter()
    .any(|w| c.contains(w))
}

/// The branch a shell command switches to or creates, if any.
fn branch_of(command: &str) -> Option<String> {
    for segment in command.split(['&', ';', '|', '\n']) {
        let words: Vec<&str> = segment.split_whitespace().collect();
        let Some(git) = words.iter().position(|w| *w == "git") else { continue };
        let rest = &words[git + 1..];
        let Some(verb) = rest.iter().position(|w| *w == "switch" || *w == "checkout") else { continue };
        let args = &rest[verb + 1..];
        let creates = args.iter().any(|a| matches!(*a, "-c" | "-C" | "-b" | "-B"));
        let first = args.iter().find(|a| !a.starts_with('-') && !a.contains("origin/"));
        if let Some(name) = first
            && (creates || !name.contains('.'))
            && *name != "--"
        {
            return Some(name.trim_matches(['"', '\'']).to_string());
        }
    }
    None
}

/// The exit status in a shell or check result: "Exit: N" at the start of its output.
pub fn passed(result: &Value) -> Option<bool> {
    if let Some(p) = result["passed"].as_bool() {
        return Some(p);
    }
    let text = result["output"].as_str()?;
    let code = text.strip_prefix("Exit: ")?.split('\n').next()?.trim().parse::<i64>().ok()?;
    Some(code == 0)
}

impl RunFacts {
    fn read(&mut self, path: &str, range: String) {
        if self.reads.len() >= MAX_READS && !self.reads.contains_key(path) {
            return;
        }
        self.reads.entry(path.to_string()).or_default().insert(range);
    }

    fn check(&mut self, command: &str, passed: Option<bool>) {
        self.checks.push(Check { command: short(command, 160), passed });
        if self.checks.len() > MAX_CHECKS {
            self.checks.remove(0);
        }
    }

    /// Records one finished call and its result.
    pub fn record(&mut self, name: &str, args: &Value, result: &Value) {
        self.tools += 1;
        if name == "browser" {
            let op = args["operation"].as_str().unwrap_or("");
            self.browser_failed = result.get("error").is_some();
            self.browser_last = short(op, 24);
            if !self.browser_failed {
                self.browser_uploads += usize::from(op == "upload");
                self.browser_edits += usize::from(matches!(op, "type" | "keyboard" | "select" | "check" | "uncheck"));
            }
        }
        if let Some(error) = result["error"].as_str() {
            if name == "server_shell" && args["command"].as_str().is_some_and(crate::hostjobs::deploys) {
                self.deploy = Some(Deploy::Failed);
            }
            let target = args["path"].as_str().or(args["command"].as_str()).or(args["name"].as_str()).unwrap_or("");
            self.failures.push(format!("{name} {}: {}", short(target, 80), short(error, 140)));
            if self.failures.len() > MAX_FAILURES {
                self.failures.remove(0);
            }
            return;
        }
        let operation = args["operation"].as_str().unwrap_or("");
        match name {
            "repo" if operation == "checkout" => {
                self.repository = args["repository"].as_str().map(str::to_string);
                self.working_copy = result["workingCopy"].as_str().map(str::to_string);
            }
            "repo" if operation == "push" => {
                self.pushed = true;
                if let Some(url) = result["url"].as_str().or(result["pullRequest"].as_str()) {
                    self.pull_request = Some(url.to_string());
                }
            }
            "github" => {
                // The tool returns the API's body as text: {"status":200,"body":"{...}"}.
                let body: Value = result["body"].as_str().and_then(|b| serde_json::from_str(b).ok()).unwrap_or_else(|| result.clone());
                let ok = result["status"].as_u64().is_none_or(|s| (200..300).contains(&s));
                if let Some(url) = body["html_url"].as_str().filter(|u| u.contains("/pull/") && ok) {
                    self.pull_request = Some(url.to_string());
                }
                let path = args["path"].as_str().unwrap_or("");
                if args["method"] == "PUT" && path.ends_with("/merge") && ok && body["merged"] != false {
                    self.merged = true;
                    if self.pull_request.is_none()
                        && let Some(number) = path.split('/').rev().nth(1)
                    {
                        self.pull_request = Some(format!("#{number}"));
                    }
                }
            }
            "knowledge" => {
                if let Some(skill) = args["name"].as_str() {
                    self.skills.insert(skill.to_string());
                }
            }
            "edit" => match operation {
                "view" => {
                    if let Some(list) = args["paths"].as_array() {
                        for item in list {
                            if let Some(path) = item.as_str().or(item["path"].as_str()) {
                                self.read(path, range(item));
                            }
                        }
                    } else if let Some(path) = args["path"].as_str() {
                        let r = if args["symbol"].is_string() { format!("symbol {}", args["symbol"].as_str().unwrap_or("")) } else { range(args) };
                        self.read(path, r);
                    }
                }
                "outline" => {
                    if let Some(path) = args["path"].as_str() {
                        self.read(path, "outline".into());
                    }
                }
                "search" => {}
                _ => {
                    if let Some(path) = args["path"].as_str() {
                        self.edits += 1;
                        if !self.changed.iter().any(|p| p == path) {
                            self.changed.push(path.to_string());
                        }
                    }
                    if let Some(check) = args["check"].as_str() {
                        self.check(check, passed(&result["check"]));
                    }
                }
            },
            "shell" => {
                let command = args["command"].as_str().unwrap_or("");
                if let Some(branch) = branch_of(command).filter(|_| passed(result) != Some(false)) {
                    self.branch = Some(branch);
                }
                let ok = passed(result) == Some(true);
                if ok && ["git commit", "git cherry-pick", "git am ", "git revert"].iter().any(|k| command.contains(k)) && !command.contains("--abort") {
                    self.commits += 1;
                }
                if command.contains("git push") && ok {
                    self.pushed = true;
                }
                if ok && command.contains("gh pr create")
                    && let Some(url) = result["output"].as_str().and_then(|o| o.split_whitespace().find(|w| w.contains("/pull/")))
                {
                    self.pull_request = Some(url.to_string());
                }
                if ok && command.contains("gh pr merge") {
                    self.merged = true;
                }
                if is_check(command) {
                    self.check(command, passed(result));
                }
            }
            "server_shell" => {
                let command = args["command"].as_str().unwrap_or("");
                if crate::hostjobs::deploys(command) {
                    self.deploy = Some(if result["background"] == true {
                        Deploy::Running
                    } else if passed(result) == Some(true) {
                        Deploy::Live
                    } else {
                        Deploy::Failed
                    });
                    self.healthy = false;
                }
                let output = result["output"].as_str().unwrap_or("");
                if command.contains("/health") && passed(result) == Some(true) && output.contains("\"ok\":true") && self.deploy == Some(Deploy::Live) {
                    self.healthy = true;
                }
            }
            _ => {}
        }
    }

    /// A background job on the host finished: a deploy is live or failed by its exit code.
    pub fn host_job_finished(&mut self, command: &str, exit: Option<i64>) {
        if crate::hostjobs::deploys(command) {
            self.deploy = Some(if exit == Some(0) { Deploy::Live } else { Deploy::Failed });
        }
    }

    /// A background job finished: a test, typecheck or build counts as a check with its exit code.
    pub fn job_finished(&mut self, command: &str, exit: Option<i64>) {
        if is_check(command) {
            self.check(command, exit.map(|code| code == 0));
        }
    }

    /// Whether a skill was read earlier in this run.
    pub fn has_skill(&self, name: &str) -> bool {
        self.skills.contains(name)
    }

    /// The facts as one compact block for the model, after a summary.
    pub fn block(&self) -> String {
        let mut lines = vec!["[Run facts, kept by the runtime: verified, survive summaries]".to_string()];
        if !self.browser_last.is_empty() {
            lines.push(format!("- Browser: {} file selections, {} form actions. Last: {} (error: {}). These do not establish save or publish.", self.browser_uploads, self.browser_edits, self.browser_last, self.browser_failed));
        }
        if let Some(r) = &self.repository {
            lines.push(format!("- Repository: {r}{}", self.working_copy.as_deref().map(|w| format!(", working copy {w}")).unwrap_or_default()));
        }
        if let Some(b) = &self.branch {
            lines.push(format!("- Branch: {b} (already created; use git switch {b}, never switch -C)"));
        }
        if !self.changed.is_empty() {
            lines.push(format!("- Files changed ({} edits): {}", self.edits, self.changed.join(", ")));
        }
        if self.commits > 0 {
            lines.push(format!("- Commits made: {}", self.commits));
        }
        if !self.skills.is_empty() {
            lines.push(format!("- Skills already read (do not reload): {}", self.skills.iter().cloned().collect::<Vec<_>>().join(", ")));
        }
        if !self.reads.is_empty() {
            let reads: Vec<String> = self.reads.iter().map(|(p, r)| format!("{p} [{}]", r.iter().cloned().collect::<Vec<_>>().join(", "))).collect();
            lines.push(format!("- Files read (files kept open below are current: do not read those again; of the others re-read only exact ranges you need): {}", reads.join("; ")));
        }
        for c in &self.checks {
            let state = match c.passed { Some(true) => "passed", Some(false) => "FAILED", None => "ran" };
            lines.push(format!("- Check {state}: {}", c.command));
        }
        if !self.failures.is_empty() {
            lines.push(format!("- Failed actions (do not repeat as they were): {}", self.failures.join(" | ")));
        }
        if self.pushed {
            lines.push("- Branch pushed to the remote".to_string());
        }
        if let Some(pr) = &self.pull_request {
            lines.push(format!("- Pull request: {pr}{}", if self.merged { " (merged)" } else { "" }));
        }
        if let Some(deploy) = self.deploy {
            lines.push(format!("- Deploy: {}{}", match deploy { Deploy::Running => "running in the background", Deploy::Live => "finished, live", Deploy::Failed => "FAILED" }, if self.healthy { "; health check ok" } else { "" }));
        }
        lines.join("\n")
    }
}

/// A view's range label: "all", or "a-b".
fn range(item: &Value) -> String {
    match (item["start"].as_u64(), item["end"].as_u64()) {
        (None, None) => "all".into(),
        (s, e) => format!("{}-{}", s.unwrap_or(1), e.map(|e| e.to_string()).unwrap_or_else(|| "end".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn facts_follow_the_work_and_survive_as_one_block() {
        let mut f = RunFacts::default();
        f.record("repo", &json!({"operation":"checkout","repository":"acme-inc/Acme"}), &json!({"workingCopy":"/outputs/work/Acme"}));
        f.record("knowledge", &json!({"name":"coding-workflow"}), &json!({"skill":"..."}));
        f.record("shell", &json!({"command":"cd /outputs/work/Acme && git switch -c fix/zev-themes origin/main"}), &json!({"output":"Exit: 0\n"}));
        f.record("edit", &json!({"operation":"view","paths":["/w/Zev.tsx",{"path":"/w/turn.ts","start":10,"end":80}]}), &json!({"files":[]}));
        f.record("edit", &json!({"operation":"outline","path":"/w/zev.css"}), &json!({}));
        f.record("edit", &json!({"operation":"replace","path":"/w/turn.ts","check":"npx tsc --noEmit -p dashboard"}), &json!({"replaced":"/w/turn.ts","check":{"exit":2,"passed":false}}));
        f.record("edit", &json!({"operation":"replace","path":"/w/turn.ts"}), &json!({"replaced":"/w/turn.ts"}));
        f.record("shell", &json!({"command":"npx tsc --noEmit"}), &json!({"output":"Exit: 0\n"}));
        f.record("shell", &json!({"command":"git commit -am fix"}), &json!({"output":"Exit: 0\n"}));
        f.record("repo", &json!({"operation":"checkout","repository":"acme-inc/Acme"}), &json!({"error":"Cannot save scratch file"}));
        assert!(f.has_skill("coding-workflow"));
        assert_eq!(f.branch.as_deref(), Some("fix/zev-themes"));
        assert_eq!((f.edits, f.changed.len(), f.commits), (2, 1, 1));
        assert_eq!(f.checks[0].passed, Some(false));
        assert_eq!(f.checks[1].passed, Some(true));
        let block = f.block();
        for want in ["acme-inc/Acme", "fix/zev-themes", "never switch -C", "/w/turn.ts", "coding-workflow", "/w/turn.ts [10-80]", "/w/zev.css [outline]", "FAILED", "Cannot save scratch file"] {
            assert!(block.contains(want), "{want} in {block}");
        }
    }

    #[test]
    fn only_commits_and_pushes_that_succeeded_count() {
        let mut f = RunFacts::default();
        f.record("shell", &json!({"command":"git commit -m x"}), &json!({"output":"Exit: 1\nnothing to commit"}));
        f.record("shell", &json!({"command":"git push origin fix/a"}), &json!({"output":"Exit: 128\nrejected"}));
        f.record("shell", &json!({"command":"git commit -m x"}), &json!({"output":"no exit line"}));
        assert_eq!((f.commits, f.pushed), (0, false));
        f.record("shell", &json!({"command":"git push -u origin fix/a"}), &json!({"output":"Exit: 0\n"}));
        assert!(f.pushed);
        f.job_finished("cd dashboard && npx tsc --noEmit", Some(0));
        f.job_finished("npm run build", Some(1));
        f.job_finished("sleep 5", Some(0));
        assert_eq!(f.checks.iter().map(|c| c.passed).collect::<Vec<_>>(), vec![Some(true), Some(false)]);
    }

    #[test]
    fn branches_are_read_from_git_commands() {
        assert_eq!(branch_of("git -C /w switch -c fix/a origin/main").as_deref(), Some("fix/a"));
        assert_eq!(branch_of("cd /w && git checkout -b feat-x").as_deref(), Some("feat-x"));
        assert_eq!(branch_of("git switch fix/a").as_deref(), Some("fix/a"));
        assert_eq!(branch_of("git checkout -- src/a.ts"), None);
        assert_eq!(branch_of("git status"), None);
        assert!(is_check("cd dashboard && npx tsc --noEmit"));
        assert!(!is_check("cat package.json"));
    }
}
