//! Private owner login: Argon2id, short-lived challenges, TOTP and revocable cookies.
use crate::{ApiError, Res, bad, vault};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use axum::{
    Json,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use totp_rs::{Builder, Secret, Totp};

const SESSION: &str = "__Host-zev_session";
const CHALLENGE: &str = "__Host-zev_challenge";
const TEMP_SECONDS: u64 = 600;
const DAY: u64 = 24 * 60 * 60;
/// The most sessions kept; past it the oldest are dropped, never all of them.
const MAX_SESSIONS: usize = 64;
/// The session cookie is Lax so opening ZevBot from a link, a notification or the home screen keeps
/// the owner signed in. Every request that changes something still needs a same-origin Origin
/// header (see the auth middleware), so Lax adds no cross-site request risk.
const SESSION_SAME_SITE: &str = "Lax";
/// How long a signed-in browser stays signed in without use: ZEV_SESSION_DAYS (1 to 180, default
/// 30). Each day of use pushes the end out again, so a browser in regular use stays signed in.
fn session_seconds() -> u64 {
    parse_session_days(std::env::var("ZEV_SESSION_DAYS").ok().as_deref()) * DAY
}
fn parse_session_days(raw: Option<&str>) -> u64 {
    raw.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(30).clamp(1, 180)
}
/// Verified sessions, so a restart does not log the owner out: cookie hashes and expiry only.
const SESSIONS_FILE: &str = "owner-sessions.json";
#[derive(Clone, Serialize, Deserialize)]
struct Account {
    username: String,
    email: String,
    password: String,
    totp: Option<vault::Sealed>,
    last_step: Option<u64>,
    recovery: Vec<String>,
}
struct Session {
    expires: u64,
    verified: bool,
    pending: Option<(String, u64)>,
}
struct Challenge {
    expires: u64,
    attempts: u8,
}
#[derive(Default)]
struct Runtime {
    sessions: HashMap<String, Session>,
    challenges: HashMap<String, Challenge>,
    attempts: HashMap<String, Vec<u64>>,
}
pub struct OwnerAuth {
    data: PathBuf,
    account: Mutex<Account>,
    runtime: Mutex<Runtime>,
    hashing: tokio::sync::Semaphore,
}
static OWNER: OnceLock<OwnerAuth> = OnceLock::new();
pub fn enabled() -> bool {
    crate::env("ZEV_OWNER_LOGIN", "off") == "on"
}
fn manager() -> &'static OwnerAuth {
    OWNER.get().expect("owner login initialized")
}
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn token() -> String {
    crate::random_bytes(32)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn fingerprint(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
/// A code without the spaces people put in it.
fn tidy_code(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace()).collect()
}
/// What to tell a signed-in owner whose code was refused. Only for those who are already in.
fn code_refused(code: &str, used_before: bool) -> ApiError {
    let why = if tidy_code(code).len() != 6 {
        "Enter the six digits from your Authenticator app"
    } else if used_before {
        "Wait for the next Authenticator code (this code was just used)"
    } else {
        "Authenticator code is incorrect. Check that your phone's time is set automatically"
    };
    ApiError(StatusCode::UNAUTHORIZED, why.into())
}
fn wrong_password(e: ApiError) -> ApiError {
    if e.0 == StatusCode::UNAUTHORIZED { ApiError(e.0, "Current password is incorrect".into()) } else { e }
}
fn denied() -> ApiError {
    ApiError(
        StatusCode::UNAUTHORIZED,
        "Login or verification failed".into(),
    )
}
fn internal(_: impl std::fmt::Display) -> ApiError {
    ApiError(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Could not update account security".into(),
    )
}
fn hash(password: &str) -> Result<String, String> {
    let salt = SaltString::encode_b64(&crate::random_bytes(16))
        .map_err(|_| "Cannot generate password salt")?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|_| "Cannot hash password".into())
}
fn verify_hash(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| {
        Argon2::default()
            .verify_password(password.as_bytes(), &h)
            .is_ok()
    })
}
fn totp(secret: &str, name: &str) -> Result<Totp, ApiError> {
    Builder::new()
        .with_secret(Secret::try_from_base32(secret).map_err(internal)?)
        .with_account_name(name.to_string())
        .with_issuer(Some("ZevBot"))
        .with_skew(1)
        .build()
        .map_err(internal)
}
fn load_sessions(data: &Path) -> HashMap<String, Session> {
    let stored: HashMap<String, u64> = std::fs::read(data.join(SESSIONS_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let time = now();
    stored
        .into_iter()
        .filter(|(_, expires)| *expires > time && *expires <= time + session_seconds())
        .map(|(id, expires)| {
            let session = Session {
                expires,
                verified: true,
                pending: None,
            };
            (id, session)
        })
        .collect()
}
pub fn initialize(data: &Path, password: &str) -> Result<(), String> {
    let path = data.join("owner.json");
    let account = if path.exists() {
        serde_json::from_slice::<Account>(
            &std::fs::read(&path).map_err(|_| "Cannot read owner account")?,
        )
        .map_err(|_| "Invalid owner account")?
    } else {
        if password.is_empty() {
            return Err("Initial owner password is required".into());
        }
        let a = Account {
            username: crate::env("AUTH_USERNAME", "owner"),
            email: crate::env("AUTH_EMAIL", ""),
            password: hash(password)?,
            totp: None,
            last_step: None,
            recovery: vec![],
        };
        vault::private_write(&path, &serde_json::to_vec(&a).unwrap())?;
        a
    };
    if account.username.trim().is_empty() || PasswordHash::new(&account.password).is_err() {
        return Err("Invalid owner credentials".into());
    }
    OWNER
        .set(OwnerAuth {
            data: data.to_path_buf(),
            account: Mutex::new(account),
            runtime: Mutex::new(Runtime {
                sessions: load_sessions(data),
                ..Default::default()
            }),
            hashing: tokio::sync::Semaphore::new(2),
        })
        .map_err(|_| "Owner login already initialized".into())
}
impl OwnerAuth {
    fn persist(&self, account: &Account) -> Result<(), ApiError> {
        vault::private_write(
            &self.data.join("owner.json"),
            &serde_json::to_vec(account).map_err(internal)?,
        )
        .map_err(internal)
    }
    /// Saves verified sessions. Unverified ones hold a pending TOTP secret and stay in memory.
    fn save_sessions(&self, r: &Runtime) {
        let time = now();
        let verified: HashMap<&String, u64> = r
            .sessions
            .iter()
            .filter(|(_, s)| s.verified && s.expires > time)
            .map(|(id, s)| (id, s.expires))
            .collect();
        let saved = serde_json::to_vec(&verified)
            .map_err(|e| e.to_string())
            .and_then(|bytes| vault::private_write(&self.data.join(SESSIONS_FILE), &bytes));
        if let Err(e) = saved {
            eprintln!("Cannot save owner sessions: {e}");
        }
    }
    fn limit(&self, headers: &HeaderMap) -> Result<(), ApiError> {
        let ip = headers
            .get("x-real-ip")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("local");
        let mut r = self.runtime.lock().unwrap();
        let time = now();
        r.attempts
            .retain(|_, times| times.last().is_some_and(|t| t + TEMP_SECONDS > time));
        if r.attempts.len() >= 1024 && !r.attempts.contains_key(ip) {
            return Err(ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "Try again later".into(),
            ));
        }
        let attempts = r.attempts.entry(ip.to_string()).or_default();
        attempts.retain(|t| t + TEMP_SECONDS > time);
        if attempts.len() >= 20 {
            return Err(ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many attempts. Try again in ten minutes.".into(),
            ));
        }
        attempts.push(time);
        Ok(())
    }
    fn prune(r: &mut Runtime) {
        let time = now();
        r.sessions.retain(|_, v| v.expires > time);
        r.challenges.retain(|_, v| v.expires > time);
    }
    /// Drops unfinished sign-ins first, then the sessions closest to ending, until one more fits.
    fn make_room(r: &mut Runtime) {
        while r.sessions.len() >= MAX_SESSIONS {
            let Some(oldest) = r
                .sessions
                .iter()
                .min_by_key(|(_, s)| (s.verified, s.expires))
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            r.sessions.remove(&oldest);
        }
    }
    /// Extends a signed-in session that was last extended over a day ago, and returns the
    /// refreshed cookie. Called on every request, so a browser in use never runs out.
    pub fn renew(&self, id: &str, value: &str) -> Option<String> {
        let mut r = self.runtime.lock().unwrap();
        let time = now();
        let length = session_seconds();
        let session = r.sessions.get_mut(id).filter(|s| s.verified && s.expires > time)?;
        if session.expires + DAY > time + length {
            return None;
        }
        session.expires = time + length;
        self.save_sessions(&r);
        Some(set_cookie(SESSION, value, length, SESSION_SAME_SITE))
    }
    fn session(&self, verified: bool) -> String {
        let id = token();
        let mut r = self.runtime.lock().unwrap();
        Self::prune(&mut r);
        Self::make_room(&mut r);
        r.sessions.insert(
            fingerprint(&id),
            Session {
                expires: now()
                    + if verified {
                        session_seconds()
                    } else {
                        TEMP_SECONDS
                    },
                verified,
                pending: None,
            },
        );
        self.save_sessions(&r);
        id
    }
    fn factor(&self, account: &mut Account, code: &str, recovery: bool) -> Result<(), ApiError> {
        // Authenticator shows "123 456", and people type or paste it like that.
        let code = &tidy_code(code);
        if recovery && code.len() == 32 {
            let digest = fingerprint(code);
            if let Some(i) = account
                .recovery
                .iter()
                .position(|r| crate::same(r.as_bytes(), digest.as_bytes()))
            {
                account.recovery.remove(i);
                return Ok(());
            }
        }
        if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
            return Err(denied());
        }
        let secret = vault::unseal(
            &self.data,
            "owner-totp",
            account.totp.as_ref().ok_or_else(denied)?,
        )
        .map_err(internal)?;
        let step = totp(
            std::str::from_utf8(&secret).map_err(internal)?,
            &account.username,
        )?
        .check(code, now())
        .filter(|s| account.last_step.is_none_or(|last| *s > last))
        .ok_or_else(denied)?;
        account.last_step = Some(step);
        Ok(())
    }
    /// `factor` for an owner who is signed in: says what is wrong with the code.
    fn own_factor(&self, account: &mut Account, code: &str) -> Result<(), ApiError> {
        let last = account.last_step.take();
        let right = self.factor(account, code, false);
        let used = right.is_ok() && last.is_some_and(|l| account.last_step.is_none_or(|step| step <= l));
        if right.as_ref().is_err_and(|e| e.0 != StatusCode::UNAUTHORIZED) {
            return right;
        }
        if right.is_err() || used {
            account.last_step = last;
            return Err(code_refused(code, used));
        }
        Ok(())
    }
    async fn password(&self, body: &Value, field: &str) -> Result<String, ApiError> {
        let pass = body[field]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 1024)
            .ok_or_else(denied)?
            .to_string();
        let hash = self.account.lock().unwrap().password.clone();
        let copy = hash.clone();
        let _permit = self
            .hashing
            .try_acquire()
            .map_err(|_| ApiError(StatusCode::TOO_MANY_REQUESTS, "Try again shortly".into()))?;
        if !tokio::task::spawn_blocking(move || verify_hash(&pass, &copy))
            .await
            .map_err(internal)?
        {
            return Err(denied());
        }
        Ok(hash)
    }
}
pub fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .filter_map(|v| v.trim().split_once('='))
        .find_map(|(k, v)| (k == name).then_some(v))
}
pub fn session_id(headers: &HeaderMap) -> Option<String> {
    cookie(headers, SESSION).map(fingerprint)
}
pub fn authorized_id(id: &str, full: bool) -> bool {
    let r = manager().runtime.lock().unwrap();
    r.sessions
        .get(id)
        .is_some_and(|s| s.expires > now() && (!full || s.verified))
}
pub fn authorized(headers: &HeaderMap, full: bool) -> bool {
    session_id(headers).is_some_and(|id| authorized_id(&id, full))
}
/// The refreshed session cookie for this request, when the session is due an extension.
pub fn renewal(headers: &HeaderMap) -> Option<String> {
    let value = cookie(headers, SESSION)?;
    manager().renew(&fingerprint(value), value)
}
pub fn same_origin(headers: &HeaderMap) -> bool {
    headers
        .get(header::ORIGIN)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|h| {
            Some(h)
                == std::env::var("ZEV_OWNER_ORIGIN")
                    .ok()
                    .and_then(|s| vault::origin(&s).ok())
                    .as_deref()
        })
}
pub fn set_cookie(name: &str, value: &str, age: u64, same_site: &str) -> String {
    format!("{name}={value}; Path=/; HttpOnly; Secure; SameSite={same_site}; Max-Age={age}")
}
fn response(value: Value, cookies: Vec<String>) -> Response {
    let mut r = Json(value).into_response();
    for c in cookies {
        r.headers_mut()
            .append(header::SET_COOKIE, c.parse().unwrap());
    }
    r
}
pub async fn login(headers: HeaderMap, Json(body): Json<Value>) -> Result<Response, ApiError> {
    let m = manager();
    m.limit(&headers)?;
    let hash = m.password(&body, "password").await?;
    let a = m.account.lock().unwrap();
    let id = body["identifier"].as_str().unwrap_or("").trim();
    if hash != a.password
        || !(id.eq_ignore_ascii_case(&a.username)
            || (!a.email.is_empty() && id.eq_ignore_ascii_case(&a.email)))
    {
        return Err(denied());
    }
    if a.totp.is_none() {
        return Ok(response(
            json!({"setupRequired":true}),
            vec![set_cookie(
                SESSION,
                &m.session(false),
                TEMP_SECONDS,
                SESSION_SAME_SITE,
            )],
        ));
    }
    let id = token();
    let mut r = m.runtime.lock().unwrap();
    OwnerAuth::prune(&mut r);
    if r.challenges.len() >= 128 {
        return Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "Try again later".into(),
        ));
    }
    r.challenges.insert(
        fingerprint(&id),
        Challenge {
            expires: now() + TEMP_SECONDS,
            attempts: 0,
        },
    );
    Ok(response(
        json!({"secondFactorRequired":true}),
        vec![set_cookie(CHALLENGE, &id, TEMP_SECONDS, "Strict")],
    ))
}
pub async fn verify(headers: HeaderMap, Json(body): Json<Value>) -> Result<Response, ApiError> {
    let m = manager();
    m.limit(&headers)?;
    let id = cookie(&headers, CHALLENGE)
        .map(fingerprint)
        .ok_or_else(denied)?;
    let mut a = m.account.lock().unwrap();
    let mut r = m.runtime.lock().unwrap();
    OwnerAuth::prune(&mut r);
    let c = r
        .challenges
        .get_mut(&id)
        .filter(|c| c.attempts < 5)
        .ok_or_else(denied)?;
    c.attempts += 1;
    let mut updated = a.clone();
    m.factor(&mut updated, body["code"].as_str().unwrap_or(""), true)?;
    m.persist(&updated)?;
    *a = updated;
    r.challenges.remove(&id);
    drop(r);
    drop(a);
    Ok(response(
        json!({"ok":true}),
        vec![
            set_cookie(CHALLENGE, "", 0, "Strict"),
            set_cookie(SESSION, &m.session(true), session_seconds(), SESSION_SAME_SITE),
        ],
    ))
}
pub async fn status(headers: HeaderMap) -> Res {
    if !authorized(&headers, false) {
        return Err(denied());
    }
    let a = manager().account.lock().unwrap();
    Ok(Json(
        json!({"username":a.username,"email":a.email,"totpEnabled":a.totp.is_some(),"setupRequired":!authorized(&headers,true),"recoveryCodesRemaining":a.recovery.len()}),
    ))
}
pub async fn setup(headers: HeaderMap, Json(body): Json<Value>) -> Res {
    let m = manager();
    m.limit(&headers)?;
    let hash = m.password(&body, "password").await.map_err(wrong_password)?;
    let mut a = m.account.lock().unwrap();
    if hash != a.password {
        return Err(denied());
    }
    if a.totp.is_some() {
        let mut updated = a.clone();
        m.own_factor(&mut updated, body["code"].as_str().unwrap_or(""))?;
        m.persist(&updated)?;
        *a = updated;
    }
    let secret = Secret::from(crate::random_bytes(20));
    let encoded = secret.to_base32();
    let t = totp(&encoded, &a.username)?;
    let qr = t.to_qr_base64().map_err(internal)?;
    let id = session_id(&headers).ok_or_else(denied)?;
    let mut r = m.runtime.lock().unwrap();
    let session = r
        .sessions
        .get_mut(&id)
        .filter(|s| s.expires > now())
        .ok_or_else(denied)?;
    session.pending = Some((encoded.clone(), now() + TEMP_SECONDS));
    Ok(Json(
        json!({"secret":encoded,"qr":format!("data:image/png;base64,{qr}")}),
    ))
}
pub async fn confirm(headers: HeaderMap, Json(body): Json<Value>) -> Result<Response, ApiError> {
    let m = manager();
    m.limit(&headers)?;
    let mut a = m.account.lock().unwrap();
    let mut r = m.runtime.lock().unwrap();
    let id = session_id(&headers).ok_or_else(denied)?;
    let session = r
        .sessions
        .get_mut(&id)
        .filter(|s| s.expires > now())
        .ok_or_else(denied)?;
    let (secret, expires) = session
        .pending
        .as_ref()
        .filter(|(_, e)| *e > now())
        .ok_or_else(denied)?;
    let code = tidy_code(body["code"].as_str().unwrap_or(""));
    if code.len() != 6 {
        return Err(code_refused(&code, false));
    }
    let step = totp(secret, &a.username)?
        .check(&code, now())
        .ok_or_else(|| code_refused(&code, false))?;
    let _ = expires;
    let recovery: Vec<_> = (0..8).map(|_| token()[..32].to_string()).collect();
    let mut updated = a.clone();
    updated.totp = Some(vault::seal(&m.data, "owner-totp", secret.as_bytes()).map_err(internal)?);
    updated.last_step = Some(step);
    updated.recovery = recovery.iter().map(|s| fingerprint(s)).collect();
    m.persist(&updated)?;
    *a = updated;
    session.pending = None;
    session.verified = true;
    session.expires = now() + session_seconds();
    r.sessions.retain(|key, _| key == &id);
    r.challenges.clear();
    m.save_sessions(&r);
    Ok(response(
        json!({"ok":true,"recoveryCodes":recovery}),
        vec![set_cookie(
            SESSION,
            cookie(&headers, SESSION).ok_or_else(denied)?,
            session_seconds(),
            SESSION_SAME_SITE,
        )],
    ))
}
pub async fn update(headers: HeaderMap, Json(body): Json<Value>) -> Result<Response, ApiError> {
    let m = manager();
    m.limit(&headers)?;
    if !authorized(&headers, true) {
        return Err(denied());
    }
    let hash = m.password(&body, "currentPassword").await.map_err(wrong_password)?;
    let username = body["username"].as_str().unwrap_or("").trim().to_string();
    let email = body["email"].as_str().unwrap_or("").trim().to_string();
    if username.is_empty()
        || username.len() > 80
        || username.contains(char::is_whitespace)
        || email.len() > 254
        || (!email.is_empty() && (!email.contains('@') || email.contains(char::is_whitespace)))
    {
        return Err(bad("Enter a valid username and optional email"));
    }
    let password = body["password"].as_str().unwrap_or("").to_string();
    if !password.is_empty() && (password.len() < 12 || password.len() > 1024) {
        return Err(bad("Use a password between 12 and 1024 bytes"));
    }
    let new_hash = if password.is_empty() {
        None
    } else {
        Some(
            tokio::task::spawn_blocking(move || self::hash(&password))
                .await
                .map_err(internal)?
                .map_err(internal)?,
        )
    };
    let mut a = m.account.lock().unwrap();
    if hash != a.password {
        return Err(denied());
    }
    let mut updated = a.clone();
    m.own_factor(&mut updated, body["code"].as_str().unwrap_or(""))?;
    updated.username = username;
    updated.email = email;
    if let Some(hash) = new_hash {
        updated.password = hash;
    }
    m.persist(&updated)?;
    *a = updated;
    let mut r = m.runtime.lock().unwrap();
    r.sessions.clear();
    r.challenges.clear();
    m.save_sessions(&r);
    drop(r);
    crate::push::revoke(&m.data);
    Ok(response(
        json!({"ok":true,"loginRequired":true}),
        vec![
            set_cookie(SESSION, "", 0, SESSION_SAME_SITE),
            set_cookie(CHALLENGE, "", 0, "Strict"),
        ],
    ))
}
pub async fn logout(headers: HeaderMap) -> Response {
    if let Some(id) = session_id(&headers) {
        let m = manager();
        let mut r = m.runtime.lock().unwrap();
        r.sessions.remove(&id);
        m.save_sessions(&r);
    }
    response(
        json!({"ok":true}),
        vec![
            set_cookie(SESSION, "", 0, SESSION_SAME_SITE),
            set_cookie(CHALLENGE, "", 0, "Strict"),
        ],
    )
}
pub async fn check(headers: HeaderMap) -> StatusCode {
    if authorized(&headers, true) {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::UNAUTHORIZED
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn argon_password_and_totp_replay() {
        let dir = std::env::temp_dir().join(format!("zev-auth-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let secret = Secret::from(crate::random_bytes(20)).to_base32();
        let mut a = Account {
            username: "owner".into(),
            email: String::new(),
            password: hash("A secure test password").unwrap(),
            totp: Some(vault::seal(&dir, "owner-totp", secret.as_bytes()).unwrap()),
            last_step: None,
            recovery: vec![fingerprint("01234567890123456789012345678901")],
        };
        assert!(verify_hash("A secure test password", &a.password));
        assert!(!verify_hash("wrong", &a.password));
        let m = OwnerAuth {
            data: dir.clone(),
            account: Mutex::new(a.clone()),
            runtime: Mutex::default(),
            hashing: tokio::sync::Semaphore::new(2),
        };
        let code = totp(&secret, "owner").unwrap().generate(now()).to_string();
        let spaced = format!("{} {}", &code[..3], &code[3..]);
        assert!(m.factor(&mut a, &spaced, false).is_ok(), "a space inside the code is fine");
        assert!(m.factor(&mut a, &code, false).is_err());
        // Signed in, the owner is told what is wrong; the used code still does not count.
        let step = a.last_step;
        assert!(m.own_factor(&mut a, &code).unwrap_err().1.contains("next Authenticator code"));
        assert!(m.own_factor(&mut a, "12").unwrap_err().1.contains("six digits"));
        assert_eq!(a.last_step, step);
        a.last_step = None;
        assert!(m.own_factor(&mut a, &spaced).is_ok());
        assert!(
            m.factor(&mut a, "01234567890123456789012345678901", true)
                .is_ok()
        );
        assert!(
            m.factor(&mut a, "01234567890123456789012345678901", true)
                .is_err()
        );
        assert!(
            !String::from_utf8(std::fs::read(dir.join("vault/key")).unwrap())
                .unwrap_or_default()
                .contains(&secret)
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
    fn test_manager() -> (OwnerAuth, PathBuf) {
        let dir = std::env::temp_dir().join(format!("zev-auth-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let m = OwnerAuth {
            data: dir.clone(),
            account: Mutex::new(Account {
                username: "owner".into(),
                email: String::new(),
                password: String::new(),
                totp: None,
                last_step: None,
                recovery: vec![],
            }),
            runtime: Mutex::default(),
            hashing: tokio::sync::Semaphore::new(2),
        };
        (m, dir)
    }
    #[test]
    fn a_session_lasts_weeks_and_is_extended_by_use() {
        assert_eq!(parse_session_days(None), 30);
        assert_eq!(parse_session_days(Some("0")), 1);
        assert_eq!(parse_session_days(Some("999")), 180);
        assert_eq!(parse_session_days(Some("7")), 7);
        let (m, dir) = test_manager();
        let value = m.session(true);
        let id = fingerprint(&value);
        let ends = m.runtime.lock().unwrap().sessions[&id].expires;
        assert!(ends >= now() + session_seconds() - 5);
        // Just signed in: nothing to extend yet.
        assert!(m.renew(&id, &value).is_none());
        // Signed in a few days ago (or an old 8-hour session from before): extended, cookie Lax.
        m.runtime.lock().unwrap().sessions.get_mut(&id).unwrap().expires = now() + 3600;
        let cookie = m.renew(&id, &value).unwrap();
        assert!(cookie.contains("SameSite=Lax") && cookie.contains(&format!("Max-Age={}", session_seconds())));
        assert!(m.runtime.lock().unwrap().sessions[&id].expires > now() + session_seconds() - 5);
        // An unfinished sign-in is never extended.
        let half = m.session(false);
        assert!(m.renew(&fingerprint(&half), &half).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn many_sign_ins_drop_the_oldest_not_everyone() {
        let (m, dir) = test_manager();
        let first = fingerprint(&m.session(true));
        let mine = m.session(true);
        for _ in 0..MAX_SESSIONS + 5 {
            m.session(false);
        }
        let r = m.runtime.lock().unwrap();
        assert!(r.sessions.len() <= MAX_SESSIONS);
        assert!(r.sessions.contains_key(&first) && r.sessions.contains_key(&fingerprint(&mine)));
        drop(r);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn verified_sessions_survive_a_restart_as_hashes() {
        let dir = std::env::temp_dir().join(format!("zev-auth-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let m = OwnerAuth {
            data: dir.clone(),
            account: Mutex::new(Account {
                username: "owner".into(),
                email: String::new(),
                password: String::new(),
                totp: None,
                last_step: None,
                recovery: vec![],
            }),
            runtime: Mutex::default(),
            hashing: tokio::sync::Semaphore::new(2),
        };
        let verified = m.session(true);
        let unverified = m.session(false);
        let file = dir.join(SESSIONS_FILE);
        let stored = std::fs::read_to_string(&file).unwrap();
        assert!(!stored.contains(&verified) && stored.contains(&fingerprint(&verified)));
        assert!(!stored.contains(&fingerprint(&unverified)));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        let restarted = load_sessions(&dir);
        assert!(restarted[&fingerprint(&verified)].verified);
        assert!(!restarted.contains_key(&fingerprint(&unverified)));
        let mut r = m.runtime.lock().unwrap();
        r.sessions.remove(&fingerprint(&verified));
        m.save_sessions(&r);
        assert!(load_sessions(&dir).is_empty());
        let too_long = json!({ fingerprint("x"): now() + session_seconds() + 60, fingerprint("y"): now() - 1 });
        std::fs::write(&file, too_long.to_string()).unwrap();
        assert!(load_sessions(&dir).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
