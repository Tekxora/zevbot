//! The run's plan: a short to-do list the agent keeps for itself. It is never shown in the chat
//! (plain messages only); a run that ends for any reason leaves no step in progress.
//! It is stored as the `question` of a "plan" message: `{type, title, steps: [{title, detail,
//! status}]}`, where status is "pending", "active" or "done".
use serde_json::{Value, json};

const MAX_STEPS: usize = 12;
const MAX_TITLE: usize = 120;
const MAX_DETAIL: usize = 240;

fn short(value: &Value, max: usize) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty()).then(|| text.chars().take(max).collect())
}

/// A new card from the model's `steps` and optional `summary`; the first step is active.
pub fn create(args: &Value) -> Result<Value, String> {
    let steps = args["steps"]
        .as_array()
        .filter(|s| !s.is_empty() && s.len() <= MAX_STEPS)
        .ok_or(format!("Give 1 to {MAX_STEPS} steps"))?;
    let steps = steps
        .iter()
        .enumerate()
        .map(|(i, step)| {
            let title = short(&step["title"], MAX_TITLE).ok_or("Every step needs a short title")?;
            Ok(json!({
                "title": title,
                "detail": short(&step["detail"], MAX_DETAIL),
                "status": if i == 0 { "active" } else { "pending" },
            }))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mut card = json!({"type": "plan", "title": short(&args["summary"], MAX_DETAIL), "steps": steps});
    let finding = steps.iter().any(|s| {
        [&s["title"], &s["detail"]].iter().any(|t| t.as_str().is_some_and(is_investigation))
    });
    if finding {
        card["hypotheses"] = json!(hypotheses(&args["hypotheses"])?);
    }
    Ok(card)
}

/// What checking a hypothesis costs, cheapest first: reading code, running something, then
/// live data, env files or the server (owner approvals).
const COSTS: &[&str] = &["read", "run", "live"];

/// A root-cause step needs 2 or 3 hypotheses, each with the evidence that would confirm or
/// rule it out, ordered cheapest first so the cheapest is checked first.
fn hypotheses(list: &Value) -> Result<Vec<Value>, String> {
    const NEED: &str = "This plan has a root-cause step: give hypotheses, 2 or 3 of {claim, check, cost}. check is the file:line, search or command that confirms or rules it out; cost is read (code in the repository), run (a test, build or script) or live (database, env files, server; costs owner approvals). For a UI bug start from the component that shows the symptom: its render condition, the status or field it compares, and where that value is set.";
    let items = list.as_array().filter(|l| (2..=3).contains(&l.len())).ok_or(NEED)?;
    let mut out = items
        .iter()
        .map(|h| {
            let claim = short(&h["claim"], MAX_DETAIL).ok_or(NEED)?;
            let check = short(&h["check"], MAX_DETAIL).ok_or(NEED)?;
            let cost = h["cost"].as_str().filter(|c| COSTS.contains(c)).ok_or(NEED)?;
            Ok(json!({"claim": claim, "check": check, "cost": cost}))
        })
        .collect::<Result<Vec<_>, String>>()?;
    if out.iter().all(|h| h["cost"] == "live") {
        return Err("Every hypothesis needs live data or server access. Add one you can check in the repository code first (the render condition, the status or field it compares, where that value is set).".into());
    }
    out.sort_by_key(|h| COSTS.iter().position(|c| h["cost"] == *c));
    Ok(out)
}

/// The order to check the plan's hypotheses in, for the model.
pub fn hypotheses_note(card: &Value) -> Option<String> {
    let list = card["hypotheses"].as_array()?;
    let lines: Vec<String> = list
        .iter()
        .enumerate()
        .map(|(i, h)| format!("{}. [{}] {} -> check {}", i + 1, h["cost"].as_str().unwrap_or(""), h["claim"].as_str().unwrap_or(""), h["check"].as_str().unwrap_or("")))
        .collect();
    Some(format!("Check the hypotheses in this order, cheapest first, and stop at the first one the evidence confirms:\n{}", lines.join("\n")))
}

fn mark(card: &mut Value, status: impl Fn(usize) -> &'static str) {
    for (i, step) in card["steps"]
        .as_array_mut()
        .into_iter()
        .flatten()
        .enumerate()
    {
        step["status"] = json!(status(i));
    }
}

/// Makes step `number` (from 1) active, the ones before it done and the rest pending.
pub fn advance(card: &mut Value, number: u64) -> Result<(), String> {
    let count = card["steps"].as_array().map_or(0, Vec::len);
    let active = usize::try_from(number)
        .ok()
        .filter(|n| (1..=count).contains(n))
        .ok_or(format!("Choose a step from 1 to {count}"))?
        - 1;
    mark(card, |i| match i.cmp(&active) {
        std::cmp::Ordering::Less => "done",
        std::cmp::Ordering::Equal => "active",
        std::cmp::Ordering::Greater => "pending",
    });
    Ok(())
}

/// After an edit to `path`, makes the first unfinished step that names the file active, when it
/// lies ahead of the current step. Returns whether the card changed.
pub fn advance_to_file(card: &mut Value, path: &str) -> bool {
    let Some(name) = std::path::Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
    else {
        return false;
    };
    let name = name.to_lowercase();
    let steps = card["steps"].as_array().cloned().unwrap_or_default();
    let current = steps
        .iter()
        .position(|s| s["status"] != "done")
        .unwrap_or(steps.len());
    let target = steps.iter().position(|s| {
        s["status"] == "pending"
            && [&s["title"], &s["detail"]]
                .iter()
                .any(|t| t.as_str().is_some_and(|t| t.to_lowercase().contains(&name)))
    });
    match target {
        Some(target) if target > current => advance(card, target as u64 + 1).is_ok(),
        _ => false,
    }
}

/// Work that ends a typical step: a commit, a review, a push or pull request, a deploy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Milestone {
    Commit,
    Review,
    PullRequest,
    Deploy,
}

impl Milestone {
    /// Words a step title or detail uses for this milestone (English and Roman Urdu).
    fn words(self) -> &'static [&'static str] {
        match self {
            Self::Commit => &["commit"],
            Self::Review => &["review"],
            Self::PullRequest => &["pr", "pull request", "push", "merge"],
            Self::Deploy => &["deploy", "live", "release"],
        }
    }
}

fn names(step: &Value, words: &[&str]) -> bool {
    [&step["title"], &step["detail"]].iter().any(|t| {
        t.as_str().is_some_and(|t| {
            let t = t.to_lowercase();
            let tokens: Vec<&str> = t.split(|c: char| !c.is_alphanumeric()).collect();
            words.iter().any(|w| {
                if w.contains(' ') {
                    t.contains(w)
                } else {
                    tokens.contains(w)
                }
            })
        })
    })
}

/// After a milestone, moves the plan to the first unfinished step that names it, when that step
/// is ahead of the current one. The steps before it are done. Returns whether the card changed.
pub fn advance_on(card: &mut Value, milestone: Milestone) -> bool {
    let steps = card["steps"].as_array().cloned().unwrap_or_default();
    let current = steps
        .iter()
        .position(|s| s["status"] != "done")
        .unwrap_or(steps.len());
    let target = steps
        .iter()
        .position(|s| s["status"] == "pending" && names(s, milestone.words()));
    match target {
        Some(target) if target > current => advance(card, target as u64 + 1).is_ok(),
        _ => false,
    }
}

/// Words of an investigation step: finding the cause or understanding code (English and
/// Roman Urdu).
const INVESTIGATION: &[&str] = &[
    "investigat", "root cause", "diagnos", "reproduc", "analy", "explore", "research", "locate",
    "jaanch", "janch", "jaach", "dhoond", "dhund", "samajh", "pata lag", "khoj", "debug", "wajah",
];

/// Whether the active step is investigation, which reads a lot before it changes anything.
pub fn investigating(card: &Value) -> bool {
    card["steps"].as_array().is_some_and(|steps| {
        steps.iter().any(|s| {
            s["status"] == "active"
                && [&s["title"], &s["detail"]].iter().any(|t| t.as_str().is_some_and(is_investigation))
        })
    })
}

/// Whether a step's words are about finding a cause or understanding code.
pub fn is_investigation(text: &str) -> bool {
    let t = text.to_lowercase();
    INVESTIGATION.iter().any(|w| t.contains(w))
}

/// After real work (an edit, a passing test or build), an active investigation step is done:
/// the next step becomes active. Returns whether the card changed.
pub fn advance_after_work(card: &mut Value) -> bool {
    let count = card["steps"].as_array().map_or(0, Vec::len);
    match active(card) {
        Some(n) if n < count && investigating(card) => advance(card, n as u64 + 1).is_ok(),
        _ => false,
    }
}

/// Whether every step is done.
pub fn finished(card: &Value) -> bool {
    card["steps"]
        .as_array()
        .is_some_and(|steps| steps.iter().all(|s| s["status"] == "done"))
}

/// The active step's number, from 1.
pub fn active(card: &Value) -> Option<usize> {
    card["steps"]
        .as_array()?
        .iter()
        .position(|s| s["status"] == "active")
        .map(|i| i + 1)
}

/// Stops the active step's spinner: the run that worked on it has ended without finishing.
pub fn pause(card: &mut Value) {
    for step in card["steps"].as_array_mut().into_iter().flatten() {
        if step["status"] == "active" {
            step["status"] = json!("pending");
        }
    }
}

/// Whether a step is still marked in progress.
pub fn running(card: &Value) -> bool {
    active(card).is_some()
}

/// A plan continued by a new run: its first unfinished step is in progress again.
/// Returns whether the card changed.
pub fn resume(card: &mut Value) -> bool {
    if running(card) || finished(card) {
        return false;
    }
    let next = card["steps"]
        .as_array()
        .and_then(|steps| steps.iter().position(|s| s["status"] != "done"));
    match next {
        Some(i) => advance(card, i as u64 + 1).is_ok(),
        None => false,
    }
}

/// Marks every step done when the run has finished its work.
pub fn finish(card: &mut Value) {
    mark(card, |_| "done");
}

/// The card as text, for the model's history and the tool result.
pub fn text(card: &Value) -> String {
    let mut out = String::from("Plan");
    if let Some(title) = card["title"].as_str() {
        out.push_str(&format!(": {title}"));
    }
    for (i, step) in card["steps"].as_array().into_iter().flatten().enumerate() {
        out.push_str(&format!(
            "\n{}. [{}] {}",
            i + 1,
            step["status"].as_str().unwrap_or("pending"),
            step["title"].as_str().unwrap_or("")
        ));
        if let Some(detail) = step["detail"].as_str() {
            out.push_str(&format!(" - {detail}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hyp() -> Value {
        json!([
            {"claim": "Data has no screenshots", "check": "SELECT screenshot FROM Theme", "cost": "live"},
            {"claim": "Card renders only for status done", "check": "Zev.tsx themeTask condition", "cost": "read"}
        ])
    }

    #[test]
    fn a_paused_plan_resumes_at_its_first_unfinished_step() {
        let mut card = create(&json!({"steps":[{"title":"A"},{"title":"B"},{"title":"C"}]})).unwrap();
        advance(&mut card, 2).unwrap();
        pause(&mut card);
        assert!(!running(&card) && !finished(&card));
        assert!(resume(&mut card));
        assert_eq!(active(&card), Some(2));
        assert!(!resume(&mut card), "a running plan is left alone");
        finish(&mut card);
        assert!(!resume(&mut card) && !running(&card));
    }

    #[test]
    fn a_root_cause_step_needs_ranked_hypotheses_with_code_first() {
        let steps = json!([{"title": "Root cause confirm"}, {"title": "Fix"}]);
        let err = create(&json!({"steps": steps})).unwrap_err();
        assert!(err.contains("hypotheses") && err.contains("render condition"), "{err}");
        let one = json!([{"claim": "a", "check": "b", "cost": "read"}]);
        assert!(create(&json!({"steps": steps, "hypotheses": one})).is_err());
        let live = json!([{"claim": "a", "check": "b", "cost": "live"}, {"claim": "c", "check": "d", "cost": "live"}]);
        assert!(create(&json!({"steps": steps, "hypotheses": live})).unwrap_err().contains("repository code first"));
        let card = create(&json!({"steps": steps, "hypotheses": hyp()})).unwrap();
        assert_eq!(card["hypotheses"][0]["cost"], "read", "cheapest first");
        assert!(hypotheses_note(&card).unwrap().contains("1. [read] Card renders only for status done -> check Zev.tsx themeTask condition"));
        let work = create(&json!({"steps": [{"title": "Fix"}, {"title": "PR"}]})).unwrap();
        assert!(work.get("hypotheses").is_none() && hypotheses_note(&work).is_none());
    }

    fn statuses(card: &Value) -> Vec<&str> {
        card["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["status"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn a_plan_starts_on_step_one_and_advances_in_order() {
        let mut card = create(&json!({
            "summary": "Reply questions se pehle save ho raha hai",
            "steps": [
                {"title": "Test likhna", "detail": "Pehle failing test"},
                {"title": "Fix karna"},
                {"title": "PR kholna", "detail": " "}
            ]
        }))
        .unwrap();
        assert_eq!(statuses(&card), ["active", "pending", "pending"]);
        assert_eq!(card["steps"][1]["detail"], Value::Null);
        assert_eq!(
            card["steps"][2]["detail"],
            Value::Null,
            "blank details are dropped"
        );
        advance(&mut card, 2).unwrap();
        assert_eq!(statuses(&card), ["done", "active", "pending"]);
        assert!(advance(&mut card, 4).is_err() && advance(&mut card, 0).is_err());
        assert_eq!(
            text(&card),
            "Plan: Reply questions se pehle save ho raha hai\n1. [done] Test likhna - Pehle failing test\n2. [active] Fix karna\n3. [pending] PR kholna"
        );
        finish(&mut card);
        assert_eq!(statuses(&card), ["done", "done", "done"]);
    }

    #[test]
    fn an_edit_moves_the_plan_to_the_step_that_names_the_file() {
        let mut card = create(&json!({"hypotheses": hyp(), "steps": [
            {"title": "Failing test likhna"},
            {"title": "Worker fix", "detail": "worker.ts mein reply baad mein save"},
            {"title": "Card design", "detail": "ZevQuestions.tsx"}
        ]}))
        .unwrap();
        assert!(!advance_to_file(&mut card, "/tmp/Acme/README.md"));
        assert!(advance_to_file(
            &mut card,
            "/tmp/Acme/dashboard/src/components/zev/ZevQuestions.tsx"
        ));
        assert_eq!(statuses(&card), ["done", "done", "active"]);
        assert!(
            !advance_to_file(&mut card, "/tmp/Acme/api/src/lib/zev/worker.ts"),
            "never moves back"
        );
    }

    #[test]
    fn milestones_move_the_plan_forward_only() {
        let mut card = create(&json!({"hypotheses": hyp(), "steps": [
            {"title": "Bug dhoondna"},
            {"title": "Fix aur tests"},
            {"title": "Review", "detail": "max 2 rounds"},
            {"title": "PR kholna"},
            {"title": "Deploy aur verify"}
        ]}))
        .unwrap();
        assert!(!advance_on(&mut card, Milestone::Commit), "no step names a commit");
        assert!(advance_on(&mut card, Milestone::Review));
        assert_eq!(statuses(&card), ["done", "done", "active", "pending", "pending"]);
        assert_eq!(active(&card), Some(3));
        assert!(advance_on(&mut card, Milestone::PullRequest));
        assert!(!advance_on(&mut card, Milestone::Review), "never moves back");
        assert!(advance_on(&mut card, Milestone::Deploy));
        assert!(!finished(&card));
        pause(&mut card);
        assert_eq!(active(&card), None);
        finish(&mut card);
        assert!(finished(&card));
        let mut words = create(&json!({"hypotheses": hyp(), "steps": [{"title": "Fix"}, {"title": "Prepare docs"}]})).unwrap();
        assert!(!advance_on(&mut words, Milestone::PullRequest), "pr is a word, not a prefix");
    }

    #[test]
    fn real_work_ends_an_investigation_step() {
        let mut card = create(&json!({"hypotheses": hyp(), "steps": [
            {"title": "Root cause confirm", "detail": "theme screenshot ka source"},
            {"title": "Themes card fix"},
            {"title": "PR"}
        ]}))
        .unwrap();
        assert!(investigating(&card));
        assert!(advance_after_work(&mut card));
        assert_eq!(statuses(&card), ["done", "active", "pending"]);
        assert!(!investigating(&card));
        assert!(!advance_after_work(&mut card), "a work step ends by milestone or by hand");
        let mut last = create(&json!({"hypotheses": hyp(), "steps": [{"title": "Bug dhoondna"}]})).unwrap();
        assert!(!advance_after_work(&mut last), "the last step ends with the run");
    }

    #[test]
    fn steps_need_short_titles() {
        assert!(create(&json!({"hypotheses": hyp(), "steps": []})).is_err());
        assert!(create(&json!({"hypotheses": hyp(), "steps": [{"title": " "}]})).is_err());
        assert!(create(&json!({"steps": vec![json!({"title": "x"}); MAX_STEPS + 1]})).is_err());
        let long = create(&json!({"hypotheses": hyp(), "steps": [{"title": "t".repeat(500)}]})).unwrap();
        assert_eq!(long["steps"][0]["title"].as_str().unwrap().len(), MAX_TITLE);
    }
}
