//! The `review` tool's second opinion: one independent pass that reports only blocking problems,
//! at most `MAX_ROUNDS` times per run, so a review can never hold a task in a loop.
use serde_json::{Value, json};

pub const MAX_ROUNDS: usize = 2;

pub const REVIEWER: &str = r#"You are a senior code reviewer giving one independent pass before a pull request. You see the goal and the diff. Report only BLOCKING problems: behaviour that is wrong or broken, a requirement of the goal that is not met, a crash, a security or data-loss risk, or a user-visible regression. Style, naming, refactors, extra abstractions, more tests, comments, accessibility polish and speculative "could"/"might" points are not blocking; list at most 3 of the most useful ones as minor. Never ask for work outside the goal, and do not flag code you cannot see in the diff. Reply with JSON only: {"verdict":"approve" or "changes","blocking":["file:line - problem - fix"],"minor":["..."]}. The verdict is approve when blocking is empty."#;

const PROCEED: &str = "Proceed: commit, push and open the pull request now. Put the minor points in the PR body; do not start another review.";

/// What the tool returns once the rounds are used up; no model call is made.
pub fn limit_reached() -> Value {
    json!({"review":"skipped","note":format!("Review limit reached ({MAX_ROUNDS} rounds per task). {PROCEED}")})
}

fn list(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// The tool result for the reviewer's reply in `round` (from 1), with the next step spelled out.
pub fn result(reply: &str, round: usize) -> Value {
    let body = reply.trim();
    let body = body
        .strip_prefix("```json")
        .or_else(|| body.strip_prefix("```"))
        .and_then(|b| b.strip_suffix("```"))
        .unwrap_or(body)
        .trim();
    let last = round >= MAX_ROUNDS;
    let Ok(parsed) = serde_json::from_str::<Value>(body) else {
        return json!({
            "round": round,
            "review": reply,
            "next": if last { PROCEED } else { "Fix only problems that break the goal, then open the PR or review once more." },
        });
    };
    let blocking = list(&parsed["blocking"]);
    let minor: Vec<String> = list(&parsed["minor"]).into_iter().take(3).collect();
    let next = if blocking.is_empty() || last {
        if blocking.is_empty() {
            PROCEED.to_string()
        } else {
            format!("Fix these blocking points without another review. {PROCEED}")
        }
    } else {
        "Fix only the blocking points, run the affected tests, then review once more (last round).".to_string()
    };
    json!({
        "round": round,
        "verdict": if blocking.is_empty() { "approve" } else { "changes" },
        "blocking": blocking,
        "minor": minor,
        "next": next,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_blocking_points_means_proceed() {
        let r = result(
            "```json\n{\"verdict\":\"changes\",\"blocking\":[],\"minor\":[\"a\",\"b\",\"c\",\"d\"]}\n```",
            1,
        );
        assert_eq!(r["verdict"], "approve");
        assert_eq!(r["minor"].as_array().unwrap().len(), 3);
        assert_eq!(r["next"], PROCEED);
    }

    #[test]
    fn blocking_points_get_one_more_round_then_the_pr() {
        let reply = r#"{"verdict":"changes","blocking":["Zev.tsx:839 - status is never done - use complete"]}"#;
        let first = result(reply, 1);
        assert_eq!(first["verdict"], "changes");
        assert!(first["next"].as_str().unwrap().contains("review once more"));
        let second = result(reply, 2);
        assert!(second["next"].as_str().unwrap().ends_with(PROCEED));
        assert!(limit_reached()["note"].as_str().unwrap().contains("2 rounds"));
    }

    #[test]
    fn a_free_text_reply_is_passed_on() {
        let r = result("Looks fine to me.", 2);
        assert_eq!(r["review"], "Looks fine to me.");
        assert_eq!(r["next"], PROCEED);
    }
}
