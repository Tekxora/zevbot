//! Smart browser tab reuse and hard anti-loop protection for all bots.
//!
//! - Parses open tabs from `agent-browser tab` output (both JSON and text formats).
//! - Matches URLs by canonical site key so `open` / `new_tab` reuse existing tabs
//!   instead of opening duplicate Gmail / X / login tabs that break OTP/signup flows.
//! - Tracks per-run repeated click/action failures and stalled browser cycles so no bot
//!   can silently loop 100+ times without progress.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BrowserTab {
    pub index: usize,
    pub raw_id: String,
    pub title: String,
    pub url: String,
    pub active: bool,
}

/// Parses `agent-browser tab` (or `tab --json`) output into structured tabs.
pub fn parse_tabs(output: &str) -> Vec<BrowserTab> {
    let body = output.strip_prefix("Exit: 0\n").unwrap_or(output).trim();
    if body.is_empty() {
        return Vec::new();
    }

    // 1) Try JSON output format if present.
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        let arr = v["data"]["tabs"]
            .as_array()
            .or_else(|| v["tabs"].as_array())
            .or_else(|| v.as_array());
        if let Some(items) = arr {
            let mut tabs = Vec::new();
            for (pos, item) in items.iter().enumerate() {
                let url = item["url"].as_str().unwrap_or("").trim().to_string();
                let title = item["title"].as_str().unwrap_or("").trim().to_string();
                let active = item["active"].as_bool().unwrap_or(false);
                let stable = item["tabId"].as_str().or_else(|| item["id"].as_str());
                let index = item["index"]
                    .as_u64()
                    .map(|n| n as usize)
                    .or_else(|| stable.and_then(|id| id.strip_prefix('t')).and_then(|n| n.parse().ok()))
                    .unwrap_or(pos);
                let raw_id = stable.map(String::from).unwrap_or_else(|| index.to_string());
                if !url.is_empty() || !title.is_empty() {
                    tabs.push(BrowserTab {
                        index,
                        raw_id,
                        title,
                        url,
                        active,
                    });
                }
            }
            if !tabs.is_empty() {
                return tabs;
            }
        }
    }

    // 2) Parse human-readable lines like:
    //    "→ [0] Home / X - https://x.com/home"
    //    "  [1] Inbox - https://mail.google.com/mail/u/0/#inbox"
    //    "→ [t1]  - about:blank"
    let mut tabs = Vec::new();
    for raw_line in body.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("[agent-browser]") || line.starts_with('⚠') {
            continue;
        }
        let (active, rest) = if let Some(r) = line.strip_prefix('→') {
            (true, r.trim())
        } else if let Some(r) = line.strip_prefix("->") {
            (true, r.trim())
        } else if let Some(r) = line.strip_prefix('*') {
            (true, r.trim())
        } else {
            (false, line)
        };

        let Some(after_open) = rest.strip_prefix('[') else {
            continue;
        };
        let Some((id_str, after_close)) = after_open.split_once(']') else {
            continue;
        };
        let id_clean = id_str.trim();
        let num_part = id_clean.strip_prefix('t').unwrap_or(id_clean);
        if num_part.is_empty() || !num_part.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        // `t3` is the tab's stable id: its number stays the same when other tabs close.
        let parsed_index = num_part.parse::<usize>().unwrap_or(tabs.len());

        let detail = after_close.trim();
        let (title, url) = if let Some((t, u)) = detail.rsplit_once(" - ") {
            (t.trim().to_string(), u.trim().to_string())
        } else if detail.starts_with("http://")
            || detail.starts_with("https://")
            || detail.starts_with("about:")
            || detail.starts_with("chrome:")
        {
            (String::new(), detail.to_string())
        } else {
            (detail.to_string(), String::new())
        };

        tabs.push(BrowserTab {
            index: parsed_index,
            raw_id: id_clean.to_string(),
            title,
            url,
            active,
        });
    }
    tabs
}

/// Canonical site key for tab deduplication.
///
/// - Treats `x.com` and `twitter.com` (with any `www.`/`mobile.`/`m.` prefix) as one site (`x.com`).
/// - Keeps Google subdomains distinct (`mail.google.com` != `ads.google.com` != `accounts.google.com`).
/// - Normalizes `www.`, `m.`, `mobile.` prefixes for general sites.
pub fn tab_site_key(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    let stripped = host
        .strip_prefix("www.")
        .or_else(|| host.strip_prefix("mobile."))
        .or_else(|| host.strip_prefix("m."))
        .unwrap_or(&host);

    if stripped == "twitter.com" || stripped == "x.com" {
        return Some("x.com".into());
    }
    if stripped.ends_with(".google.com") || stripped == "google.com" {
        return Some(stripped.to_string());
    }
    Some(stripped.to_string())
}

/// Finds an existing open tab matching the target URL's canonical site key.
pub fn find_matching_tab<'a>(tabs: &'a [BrowserTab], target_url: &str) -> Option<&'a BrowserTab> {
    let key = tab_site_key(target_url)?;
    let mut matches = tabs
        .iter()
        .filter(|t| tab_site_key(&t.url).as_deref() == Some(key.as_str()));
    let first = matches.next()?;
    if first.active {
        return Some(first);
    }
    if let Some(active_match) = matches.find(|t| t.active) {
        return Some(active_match);
    }
    Some(first)
}

/// Strips query parameters and fragments from a URL for compact, secret-safe tab summaries.
pub fn clean_tab_url(url: &str) -> String {
    if let Ok(mut parsed) = reqwest::Url::parse(url.trim()) {
        parsed.set_query(None);
        parsed.set_fragment(None);
        parsed.to_string()
    } else {
        url.chars().take(160).collect()
    }
}

/// Compact JSON summary of open tabs returned on navigation and tab operations.
pub fn tabs_summary_json(tabs: &[BrowserTab]) -> Value {
    Value::Array(
        tabs.iter()
            .map(|t| {
                json!({
                    "index": t.index,
                    "active": t.active,
                    "title": t.title.chars().take(80).collect::<String>(),
                    "url": clean_tab_url(&t.url),
                })
            })
            .collect(),
    )
}

/// Compact one-line human-readable tab list for notes.
pub fn tabs_summary_text(tabs: &[BrowserTab]) -> String {
    if tabs.is_empty() {
        return "none".into();
    }
    tabs.iter()
        .map(|t| {
            let mark = if t.active { "*" } else { "" };
            let url = clean_tab_url(&t.url);
            if t.title.is_empty() {
                format!("{mark}[{}] {url}", t.index)
            } else {
                let title: String = t.title.chars().take(40).collect();
                format!("{mark}[{}] {title} ({url})", t.index)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

// ---------------------------------------------------------------------------------------------
// Hard Anti-Loop Guard for browser tool runs

fn hash_text(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn is_read_only_browser_op(op: &str) -> bool {
    matches!(
        op,
        "snapshot" | "screenshot" | "tabs" | "wait" | "console" | "errors" | "network" | "list_profiles"
    )
}

fn is_escape_hatch_op(op: &str) -> bool {
    is_navigation_op(op)
        || matches!(
            op,
            "tabs" | "tab" | "switch_tab" | "close_tab" | "list_profiles" | "use_profile" | "switch_profile" | "screenshot"
        )
}

/// Navigation that moves the bot to a (possibly different) page. Always allowed, even while the
/// breaker is tripped, and a successful navigation resets the guard so the bot can recover.
fn is_navigation_op(op: &str) -> bool {
    matches!(op, "open" | "new_tab" | "navigate" | "goto" | "back" | "forward" | "reload")
}

/// Consecutive actual errors before non-escape browser calls are blocked.
const MAX_CONSECUTIVE_BROWSER_ERRORS: u32 = 5;
/// Consecutive stalled read-only/error steps (zero page change) before blocking.
const MAX_STALLED_STEPS: u32 = 12;

/// Per-run browser circuit breaker that detects and stops silent retry loops.
#[derive(Debug, Default)]
pub struct BrowserLoopGuard {
    failed_refs: HashMap<String, u32>,
    consecutive_failures: u32,
    stalled_steps: u32,
    last_page_hash: Option<u64>,
    breaker_trips: u32,
}

impl BrowserLoopGuard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset_on_progress(&mut self, new_hash: Option<u64>) {
        self.failed_refs.clear();
        self.consecutive_failures = 0;
        self.stalled_steps = 0;
        self.breaker_trips = 0;
        if let Some(h) = new_hash {
            self.last_page_hash = Some(h);
        }
    }

    fn ref_key(args: &Value) -> Option<String> {
        let op = args["operation"].as_str()?;
        let r = args["ref"].as_str()?.trim();
        if r.is_empty() {
            return None;
        }
        Some(format!("{op}:{r}"))
    }

    /// Checks whether a proposed browser tool call should be hard-blocked before execution.
    pub fn before(&mut self, args: &Value) -> Result<(), String> {
        let op = args["operation"].as_str().unwrap_or("");

        // Navigation is always an escape hatch: the bot can leave a broken page/modal.
        if is_navigation_op(op) {
            return Ok(());
        }

        if let Some(key) = Self::ref_key(args) {
            let count = self.failed_refs.get(&key).copied().unwrap_or(0);
            if count >= 3 {
                self.breaker_trips += 1;
                return Err(format!(
                    "BROWSER CIRCUIT BREAKER: `{key}` already failed {count} times with no page progress.                      STOP retrying this element! Take one final screenshot if needed, then immediately report                      the exact blocker to the owner (or switch to a genuinely different approach/page, e.g. `open`)."
                ));
            }
        }

        if self.consecutive_failures >= MAX_CONSECUTIVE_BROWSER_ERRORS && !is_escape_hatch_op(op) {
            self.breaker_trips += 1;
            return Err(format!(
                "BROWSER CIRCUIT BREAKER: {} consecutive browser failures without page progress.                  STOP retrying and immediately report the exact blocker (with the current URL and screenshot) to the owner,                  or navigate to a different page with `open`.",
                self.consecutive_failures
            ));
        }

        if self.stalled_steps >= MAX_STALLED_STEPS && !is_escape_hatch_op(op) {
            self.breaker_trips += 1;
            return Err(format!(
                "BROWSER CIRCUIT BREAKER: {} consecutive read-only/error browser steps produced zero page progress.                  STOP looping immediately and report the exact blocker to the owner, or navigate to a different page with `open`.",
                self.stalled_steps
            ));
        }

        Ok(())
    }

    /// Records the result of a browser tool call and optionally returns a diagnostic hint.
    pub fn after(&mut self, args: &Value, result: &Value) -> Option<String> {
        let op = args["operation"].as_str().unwrap_or("");
        let errored = result.get("error").is_some();

        // Successful profile/tab switches and navigation reset the guard completely.
        if (is_navigation_op(op)
            || matches!(op, "use_profile" | "switch_profile" | "tab" | "switch_tab" | "close_tab"))
            && !errored
        {
            let h = result["page"]
                .as_str()
                .filter(|p| !p.is_empty() && *p != "[page unchanged]")
                .map(hash_text);
            self.reset_on_progress(h);
            return None;
        }

        let page = result["page"].as_str();
        let page_changed = match page {
            Some(p) if !p.is_empty() && p != "[page unchanged]" => {
                let h = hash_text(p);
                let changed = self.last_page_hash != Some(h);
                self.last_page_hash = Some(h);
                changed
            }
            _ => false,
        };

        if errored {
            self.consecutive_failures += 1;
            self.stalled_steps += 1;
            if let Some(key) = Self::ref_key(args) {
                let entry = self.failed_refs.entry(key.clone()).or_insert(0);
                *entry += 1;
                if *entry == 2 {
                    return Some(format!(
                        "Hint: `{key}` failed twice. The element may be covered by a modal/dialog, off-screen, or disabled.                          Try keyboard `Enter`/`Space`, `Escape` to dismiss overlays, `scroll`, or inspect `screenshot` — do NOT repeat the same failing click."
                    ));
                }
                if *entry >= 3 {
                    return Some(format!(
                        "BROWSER CIRCUIT BREAKER ARMED: `{key}` failed {} times. Further attempts on `{key}` will be blocked;                          report the blocker and screenshot to the owner now, or navigate elsewhere with `open`.",
                        *entry
                    ));
                }
            }
            return None;
        }

        if is_read_only_browser_op(op) {
            // Read-only/wait steps: only real page progress counts; otherwise this may be a spin loop.
            if page_changed {
                self.stalled_steps = 0;
            } else {
                self.stalled_steps += 1;
            }
            return None;
        }

        // Successful interactive action (press, key, type, keyboard, scroll, click, hover, ...).
        // Focus/keyboard/scroll/canvas changes often leave the accessibility text unchanged, so a
        // successful action is treated as progress and never counted as a stall.
        if page_changed {
            self.reset_on_progress(self.last_page_hash);
        } else {
            self.consecutive_failures = 0;
            self.stalled_steps = 0;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_text_and_json_tabs_and_matches_domains() {
        let text = "Exit: 0\n  [0] Inbox - https://mail.google.com/mail/u/0/#inbox\n→ [1] Sign up for X - https://x.com/i/flow/signup\n";
        let tabs = parse_tabs(text);
        assert_eq!(tabs.len(), 2);
        assert!(!tabs[0].active);
        assert!(tabs[1].active);
        assert_eq!(tabs[0].index, 0);
        assert_eq!(tabs[1].index, 1);

        let m1 = find_matching_tab(&tabs, "https://twitter.com/home").unwrap();
        assert_eq!(m1.index, 1);
        let m2 = find_matching_tab(&tabs, "https://mail.google.com/").unwrap();
        assert_eq!(m2.index, 0);
        assert!(find_matching_tab(&tabs, "https://ads.google.com/aw/keywordplanner").is_none());
    }

    #[test]
    fn parses_t_prefixed_tab_ids() {
        let text = "[agent-browser] launched browser\n→ [t1]  - about:blank\n  [t2] Acme - https://www.acme.example/blog\n";
        let tabs = parse_tabs(text);
        assert_eq!(tabs.len(), 2);
        // agent-browser takes only its own stable ids (`tab t2`); `tab 1` is refused.
        assert_eq!((tabs[0].index, tabs[0].raw_id.as_str()), (1, "t1"));
        assert_eq!((tabs[1].index, tabs[1].raw_id.as_str()), (2, "t2"));
        assert_eq!(find_matching_tab(&tabs, "https://acme.example/pricing").unwrap().raw_id, "t2");
        let listed = parse_tabs(r#"{"success":true,"data":{"tabs":[{"active":true,"tabId":"t4","title":"Inbox","url":"https://mail.google.com/"}]}}"#);
        assert_eq!((listed[0].index, listed[0].raw_id.as_str()), (4, "t4"));
    }

    #[test]
    fn circuit_breaker_stops_click_snapshot_wait_retry_loop() {
        let mut guard = BrowserLoopGuard::new();
        let click = json!({"operation": "click", "ref": "e2498"});
        let snap = json!({"operation": "snapshot"});
        let wait = json!({"operation": "wait", "ms": 1000});

        assert!(guard.before(&click).is_ok());
        assert!(guard.after(&click, &json!({"error": "Browser operation failed"})).is_none());

        assert!(guard.before(&snap).is_ok());
        guard.after(&snap, &json!({"page": "[page unchanged]"}));
        assert!(guard.before(&wait).is_ok());
        guard.after(&wait, &json!({"page": "[page unchanged]"}));

        assert!(guard.before(&click).is_ok());
        let hint = guard.after(&click, &json!({"error": "Browser operation failed"}));
        assert!(hint.unwrap().contains("failed twice"));

        assert!(guard.before(&click).is_ok());
        let armed = guard.after(&click, &json!({"error": "Browser operation failed"}));
        assert!(armed.unwrap().contains("CIRCUIT BREAKER"));

        let err = guard.before(&click).unwrap_err();
        assert!(err.contains("BROWSER CIRCUIT BREAKER"));
    }

    #[test]
    fn real_page_progress_resets_guard() {
        let mut guard = BrowserLoopGuard::new();
        let click = json!({"operation": "click", "ref": "e10"});
        guard.after(&click, &json!({"error": "covered"}));
        guard.after(&click, &json!({"error": "covered"}));

        let esc = json!({"operation": "press", "key": "Escape"});
        guard.after(&esc, &json!({"page": "New page content after modal closed"}));

        assert!(guard.before(&click).is_ok());
    }

    #[test]
    fn error_free_keyboard_and_scroll_never_trip_breaker() {
        let mut guard = BrowserLoopGuard::new();
        let unchanged = json!({"page": "[page unchanged]"});
        for i in 0..15 {
            let tab = json!({"operation": "press", "key": "Tab"});
            assert!(guard.before(&tab).is_ok(), "press {i} blocked");
            guard.after(&tab, &unchanged);
            let arrow = json!({"operation": "press", "key": "ArrowDown"});
            assert!(guard.before(&arrow).is_ok(), "arrow {i} blocked");
            guard.after(&arrow, &unchanged);
            // keyboard/scroll/type return no `page` field at all.
            let kb = json!({"operation": "keyboard", "text": "x"});
            assert!(guard.before(&kb).is_ok());
            guard.after(&kb, &json!({"result": "ok"}));
            let scroll = json!({"operation": "scroll", "direction": "down"});
            assert!(guard.before(&scroll).is_ok(), "scroll {i} blocked");
            guard.after(&scroll, &json!({"result": "ok"}));
        }
        assert!(guard.before(&json!({"operation": "click", "ref": "e5"})).is_ok());
    }

    #[test]
    fn open_is_allowed_after_trip_and_resets_guard() {
        let mut guard = BrowserLoopGuard::new();
        for i in 0..5 {
            let click = json!({"operation": "click", "ref": format!("e{i}")});
            guard.after(&click, &json!({"error": "Browser operation failed"}));
        }
        let next = json!({"operation": "click", "ref": "e99"});
        assert!(guard.before(&next).unwrap_err().contains("BROWSER CIRCUIT BREAKER"));

        let open = json!({"operation": "open", "url": "https://example.com"});
        assert!(guard.before(&open).is_ok(), "open must be an escape hatch");
        guard.after(&open, &json!({"done": true, "page": "Example Domain"}));

        assert!(guard.before(&next).is_ok());
        let back = json!({"operation": "back"});
        assert!(guard.before(&back).is_ok());
    }

    #[test]
    fn failing_click_loops_still_trip_breaker() {
        let mut guard = BrowserLoopGuard::new();
        let click = json!({"operation": "click", "ref": "e2498"});
        for _ in 0..3 {
            assert!(guard.before(&click).is_ok());
            guard.after(&click, &json!({"error": "covered"}));
            // Interleaved error-free keyboard presses must not erase the same-element failures.
            let tab = json!({"operation": "press", "key": "Tab"});
            guard.after(&tab, &json!({"page": "[page unchanged]"}));
        }
        assert!(guard.before(&click).unwrap_err().contains("BROWSER CIRCUIT BREAKER"));

        let mut guard = BrowserLoopGuard::new();
        for i in 0..5 {
            guard.after(&json!({"operation": "click", "ref": format!("e{i}")}), &json!({"error": "x"}));
        }
        assert!(guard.before(&json!({"operation": "press", "key": "Enter"})).unwrap_err().contains("consecutive browser failures"));
        assert!(guard.before(&json!({"operation": "screenshot"})).is_ok());
    }

    #[test]
    fn read_only_spin_loop_still_trips_breaker() {
        let mut guard = BrowserLoopGuard::new();
        let unchanged = json!({"page": "[page unchanged]"});
        for _ in 0..12 {
            for op in ["wait", "snapshot", "screenshot"] {
                let a = json!({"operation": op});
                guard.before(&a).ok();
                guard.after(&a, &unchanged);
            }
        }
        let err = guard.before(&json!({"operation": "wait", "ms": 500})).unwrap_err();
        assert!(err.contains("zero page progress"));
        assert!(guard.before(&json!({"operation": "reload"})).is_ok());
    }
}
