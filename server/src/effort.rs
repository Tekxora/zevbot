//! How hard the model thinks in each work round. DeepSeek V4 thinks at `high` unless told
//! otherwise; in run 309 about 217k of 238k output tokens were reasoning, most of it on routine
//! rounds (view a file, run a check, apply a planned edit). Routine rounds now ask for `low`;
//! the rounds that decide the outcome keep `high`: the first round, rounds before a plan exists,
//! rounds on an investigation step, the round after a failed action, after an owner message
//! during the run, and after a runtime nudge. Endpoints that refuse the field get none (see
//! `broker::ask`).
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};

pub const LOW: &str = "low";
pub const MEDIUM: &str = "medium";
pub const HIGH: &str = "high";

/// Set when the endpoint rejected `reasoning_effort`: it is not sent again until restart.
static REFUSED: AtomicBool = AtomicBool::new(false);
pub fn refused() -> bool {
    REFUSED.load(Ordering::Relaxed)
}
pub fn mark_refused() {
    REFUSED.store(true, Ordering::Relaxed);
}

/// Models that end the stream at once when given an effort: they get none until restart.
static AVOID: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
pub fn avoid(model: &str) {
    let mut list = AVOID.lock().unwrap();
    if !list.iter().any(|m| m == model) {
        list.push(model.into());
    }
}
pub fn avoided(model: &str) -> bool {
    AVOID.lock().unwrap().iter().any(|m| m == model)
}

/// What the loop knows about the round it is about to ask for.
#[derive(Default, Clone, Copy)]
pub struct Round<'a> {
    pub number: usize,
    pub plan: Option<&'a Value>,
    /// Since the last round an action failed (guards excluded), the owner wrote during the
    /// run, or the runtime added a nudge.
    pub after_trouble: bool,
}

/// The effort for a round, or None to leave the endpoint's default. `ZEV_REASONING_EFFORT`
/// pins one value for every round; `ZEV_ADAPTIVE_EFFORT=off` sends nothing.
pub fn for_round(round: Round<'_>) -> Option<String> {
    if refused() {
        return None;
    }
    if let Some(fixed) = std::env::var("ZEV_REASONING_EFFORT").ok().map(|v| v.trim().to_lowercase()).filter(|v| matches!(v.as_str(), "low" | "medium" | "high" | "max")) {
        return Some(fixed);
    }
    if crate::env("ZEV_ADAPTIVE_EFFORT", "on") == "off" {
        return None;
    }
    Some(adaptive(round).into())
}

/// Stable effort for stateful Claude CLI sessions: respects `ZEV_REASONING_EFFORT` when
/// explicitly pinned, otherwise holds steady at `"medium"` for the entire run so the live
/// prompt cache is never broken by mid-run effort flips.
pub fn for_claude_session() -> Option<String> {
    if refused() {
        return None;
    }
    if let Some(fixed) = std::env::var("ZEV_REASONING_EFFORT")
        .ok()
        .map(|v| v.trim().to_lowercase())
        .filter(|v| matches!(v.as_str(), "low" | "medium" | "high" | "max"))
    {
        return Some(fixed);
    }
    Some(MEDIUM.into())
}

/// The adaptive choice alone, without settings.
pub fn adaptive(round: Round<'_>) -> &'static str {
    let hard = round.number <= 1
        || round.plan.is_none_or(crate::plan::investigating)
        || round.after_trouble;
    if hard { HIGH } else { LOW }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plan(active: &str) -> Value {
        json!({"steps":[{"title":"Root cause","status":"done"},{"title":active,"status":"active"},{"title":"PR","status":"pending"}]})
    }

    #[test]
    fn planning_and_debugging_rounds_think_hard_and_routine_rounds_do_not() {
        let fix = plan("turn.ts + zev.css fix");
        let investigate = plan("Find the root cause of the missing card");
        assert_eq!(adaptive(Round { number: 1, plan: Some(&fix), ..Default::default() }), HIGH, "first round");
        assert_eq!(adaptive(Round { number: 5, plan: None, ..Default::default() }), HIGH, "before the plan");
        assert_eq!(adaptive(Round { number: 5, plan: Some(&investigate), ..Default::default() }), HIGH, "investigation step");
        assert_eq!(adaptive(Round { number: 5, plan: Some(&fix), after_trouble: true }), HIGH, "after a failure, an owner message or a nudge");
        assert_eq!(adaptive(Round { number: 5, plan: Some(&fix), ..Default::default() }), LOW, "routine step");
    }

    /// Replays the 246 work rounds of run 309 (resumed plan on its UI step): every round after a
    /// failed action keeps high effort, and the routine rounds that produced most reasoning go low.
    #[test]
    fn replay_of_run_309_keeps_hard_rounds_high_and_lowers_the_rest() {
        let ui_step = plan("UI screenshots");
        let rounds: Vec<(u64, bool, String)> = include_str!("r309_effort_replay.txt")
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .map(|l| {
                let mut f = l.split_whitespace();
                (f.next().unwrap().parse().unwrap(), f.next() == Some("1"), f.next().unwrap_or("-").to_string())
            })
            .collect();
        assert_eq!(rounds.len(), 246);
        let mut failed_before = false;
        let (mut high, mut low_tokens, mut total) = (0usize, 0u64, 0u64);
        for (i, (out, failed, _tools)) in rounds.iter().enumerate() {
            let effort = adaptive(Round { number: i + 1, plan: Some(&ui_step), after_trouble: failed_before });
            if failed_before {
                assert_eq!(effort, HIGH, "round {} follows a failure", i + 1);
            }
            if effort == HIGH {
                high += 1;
            } else {
                low_tokens += out;
            }
            total += out;
            failed_before = *failed;
        }
        let expected = 1 + rounds.windows(2).filter(|w| w[0].1).count();
        assert_eq!(high, expected, "round 1 and every round after a failure, nothing else");
        assert!(high <= 16, "{high} of 246 rounds think hard");
        // The rounds that now ask for low effort produced 93% of the run's output tokens.
        assert!(low_tokens * 100 / total >= 90, "{low_tokens} of {total}");
    }

    #[test]
    fn a_refusing_endpoint_gets_no_effort() {
        assert!(for_round(Round::default()).is_some() || std::env::var("ZEV_ADAPTIVE_EFFORT").is_ok());
        mark_refused();
        assert_eq!(for_round(Round::default()), None);
        REFUSED.store(false, Ordering::Relaxed);
    }

    #[test]
    fn claude_session_effort_stays_steady_medium_by_default() {
        REFUSED.store(false, Ordering::Relaxed);
        if std::env::var("ZEV_REASONING_EFFORT").is_err() {
            assert_eq!(for_claude_session().as_deref(), Some(MEDIUM));
        }
    }
}
