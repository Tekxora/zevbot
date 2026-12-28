//! What every API handler shares: errors, field reading and who may come in.

use axum::Json;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A refusal: the status and a sentence the owner can read.
#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub String);

/// What handlers return; JSON unless they say otherwise.
pub type Res<T = Json<Value>> = Result<T, ApiError>;

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let Self(status, error) = self;
        let body = Json(json!({ "error": error }));
        (status, body).into_response()
    }
}

/// The request itself is wrong.
pub fn bad(why: impl Into<String>) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, why.into())
}

pub fn not_found(what: &str) -> ApiError {
    ApiError(StatusCode::NOT_FOUND, what.to_owned() + " not found")
}

/// The answer of a handler with nothing to tell.
pub fn done() -> Json<Value> {
    Json(json!({"ok": true}))
}

/// The text of a field without the space around it; None when it is missing or empty.
pub fn text<'a>(body: &'a Value, key: &str) -> Option<&'a str> {
    body[key].as_str().map(str::trim).filter(|text| !text.is_empty())
}

/// Compares secrets in the same time whether or not they begin alike.
pub fn same(one: &[u8], other: &[u8]) -> bool {
    let mut difference = one.len() ^ other.len();
    for (a, b) in one.iter().zip(other) {
        difference |= usize::from(a ^ b);
    }
    difference == 0
}

/// Whether an Authorization header opens the server when the login page is off: the owner's
/// password under any user name, or the token bots get for botctl.
pub fn may_enter(header: &str, password: &str, bot_token: &str) -> bool {
    match header.split_once(' ') {
        Some(("Bearer", token)) => same(token.as_bytes(), bot_token.as_bytes()),
        Some(("Basic", login)) => {
            let login = base64::engine::general_purpose::STANDARD.decode(login.trim()).unwrap_or_default();
            let colon = login.iter().position(|byte| *byte == b':');
            colon.is_some_and(|colon| same(&login[colon + 1..], password.as_bytes()))
        }
        _ => false,
    }
}

/// Best-effort client IP extraction for auth rate-limiting.
pub fn client_ip(headers: &HeaderMap) -> String {
    if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok())
        && let Some(first) = xff.split(',').next().map(str::trim).filter(|s| !s.is_empty())
    {
        return first.to_string();
    }
    if let Some(real) = headers.get("x-real-ip").and_then(|v| v.to_str().ok()).map(str::trim).filter(|s| !s.is_empty()) {
        return real.to_string();
    }
    "unknown".to_string()
}

/// Per-IP progressive backoff rate limiter for HTTP Basic Auth and login failures.
/// Prevents brute-force password guessing while keeping bounded memory usage.
pub struct AuthRateLimiter {
    entries: Mutex<HashMap<String, AuthEntry>>,
    window: Duration,
    free_failures: u32,
    max_entries: usize,
}

#[derive(Clone, Debug)]
struct AuthEntry {
    failures: u32,
    first_failure: Instant,
    blocked_until: Option<Instant>,
}

impl AuthRateLimiter {
    pub fn new(window: Duration, free_failures: u32, max_entries: usize) -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            window,
            free_failures,
            max_entries,
        }
    }

    /// Returns Ok(()) if the IP may attempt authentication, or Err(retry_after_secs) if blocked.
    pub fn check_at(&self, ip: &str, now: Instant) -> Result<(), u64> {
        let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = map.get(ip) {
            if now.duration_since(entry.first_failure) >= self.window {
                map.remove(ip);
                return Ok(());
            }
            if let Some(until) = entry.blocked_until
                && until > now
            {
                let secs = until.duration_since(now).as_secs().max(1);
                return Err(secs);
            }
        }
        Ok(())
    }

    pub fn check(&self, ip: &str) -> Result<(), u64> {
        self.check_at(ip, Instant::now())
    }

    /// Records a failed authentication attempt and applies progressive backoff after free_failures.
    pub fn record_failure_at(&self, ip: &str, now: Instant) {
        let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= self.max_entries && !map.contains_key(ip) {
            map.retain(|_, v| now.duration_since(v.first_failure) < self.window);
            if map.len() >= self.max_entries {
                if let Some(oldest) = map
                    .iter()
                    .min_by_key(|(_, v)| v.first_failure)
                    .map(|(k, _)| k.clone())
                {
                    map.remove(&oldest);
                }
            }
        }
        let entry = map.entry(ip.to_string()).or_insert(AuthEntry {
            failures: 0,
            first_failure: now,
            blocked_until: None,
        });
        if now.duration_since(entry.first_failure) >= self.window {
            entry.failures = 0;
            entry.first_failure = now;
            entry.blocked_until = None;
        }
        entry.failures = entry.failures.saturating_add(1);
        if entry.failures > self.free_failures {
            let over = (entry.failures - self.free_failures).min(8);
            // Progressive backoff: 5s, 10s, 20s, 40s, 80s, 160s, 320s, capped at 600s (10 min).
            let backoff_secs = (5u64.saturating_mul(1u64 << (over - 1))).min(600);
            entry.blocked_until = Some(now + Duration::from_secs(backoff_secs));
        }
    }

    pub fn record_failure(&self, ip: &str) {
        self.record_failure_at(ip, Instant::now());
    }

    /// Clears failure history for an IP after a successful authentication.
    pub fn record_success(&self, ip: &str) {
        let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        map.remove(ip);
    }
}

/// Shared process-wide HTTP auth rate limiter (10-minute window, 5 free failures, max 2048 IPs).
pub fn auth_rate_limiter() -> &'static AuthRateLimiter {
    static LIMITER: OnceLock<AuthRateLimiter> = OnceLock::new();
    LIMITER.get_or_init(|| AuthRateLimiter::new(Duration::from_secs(600), 5, 2048))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_password_or_the_token_opens_the_server() {
        // "me:se:cret" and "me:secret"
        assert!(may_enter("Basic bWU6c2U6Y3JldA==", "se:cret", "t0"));
        assert!(!may_enter("Basic bWU6c2VjcmV0", "se:cret", "t0"));
        assert!(may_enter("Bearer t0", "x", "t0"));
        for wrong in ["", "Basic", "Basic !!", "Basic bWU=", "Bearer", "Bearer t", "Bearer t00", "Digest t0"] {
            assert!(!may_enter(wrong, "x", "t0"), "{wrong}");
        }
        assert_eq!(text(&json!({"a": "  b "}), "a"), Some("b"));
        assert_eq!(text(&json!({"a": "  "}), "a"), None);
    }

    #[test]
    fn auth_rate_limiter_enforces_progressive_backoff_and_clears_on_success() {
        let limiter = AuthRateLimiter::new(Duration::from_secs(600), 3, 64);
        let t0 = Instant::now();
        for _ in 0..3 {
            assert!(limiter.check_at("198.51.100.10", t0).is_ok());
            limiter.record_failure_at("198.51.100.10", t0);
        }
        assert!(limiter.check_at("198.51.100.10", t0).is_ok());
        limiter.record_failure_at("198.51.100.10", t0);
        let wait1 = limiter.check_at("198.51.100.10", t0).unwrap_err();
        assert!((4..=5).contains(&wait1), "wait1={wait1}");
        assert!(limiter.check_at("198.51.100.11", t0).is_ok());
        let t1 = t0 + Duration::from_secs(6);
        assert!(limiter.check_at("198.51.100.10", t1).is_ok());
        limiter.record_failure_at("198.51.100.10", t1);
        let wait2 = limiter.check_at("198.51.100.10", t1).unwrap_err();
        assert!((9..=10).contains(&wait2), "wait2={wait2}");
        limiter.record_success("198.51.100.10");
        assert!(limiter.check_at("198.51.100.10", t1).is_ok());
    }
}
