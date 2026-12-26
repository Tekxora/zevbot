//! What every API handler shares: errors, field reading and who may come in.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use serde_json::{Value, json};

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
/// password under any user name, or the token bots get for `botctl`.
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
}
