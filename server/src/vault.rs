//! Owner-only encrypted credentials. Model tools receive metadata and results only.
use crate::{AppState, Res, bad, broker, owner_request, random_bytes};
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path as FilePath,
    sync::{Mutex, OnceLock},
    time::Duration,
};
use tokio::sync::oneshot;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Metadata {
    pub id: String,
    pub title: String,
    pub origin: String,
}
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Secret {
    pub username: String,
    pub password: String,
    /// Owner's notes (recovery hints, PIN place and the like). Encrypted with the password;
    /// left out when empty so older items keep the same bytes.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
}
/// What a scrub replaces a saved secret with in chat, logs and memory.
pub const REDACTED: &str = "[password redacted]";
/// Shortest value a chat save accepts: shorter ones would also blank out ordinary words when
/// they are scrubbed from chat, logs and memory.
pub const MIN_CHAT_SECRET: usize = 4;
#[derive(Serialize, Deserialize)]
struct Entry {
    metadata: Metadata,
    nonce: Vec<u8>,
    ciphertext: Vec<u8>,
}
struct Pending {
    bot: String,
    lane: Option<String>,
    origin: String,
    title: String,
    save_only: bool,
    reply: oneshot::Sender<bool>,
}
struct LoginStep {
    origin: String,
    secret: Secret,
    expires: std::time::Instant,
}
static STEPS: OnceLock<Mutex<HashMap<String, LoginStep>>> = OnceLock::new();
fn steps() -> &'static Mutex<HashMap<String, LoginStep>> {
    STEPS.get_or_init(Default::default)
}
fn remember_step(bot: &str, origin: &str, secret: &Secret) {
    steps().lock().unwrap().insert(
        bot.into(),
        LoginStep {
            origin: origin.into(),
            secret: secret.clone(),
            expires: std::time::Instant::now() + Duration::from_secs(600),
        },
    );
}
pub async fn continue_login(app: &AppState, bot: &str) -> Result<Value, String> {
    let (origin, secret) = {
        let mut all = steps().lock().unwrap();
        all.retain(|_, s| s.expires > std::time::Instant::now());
        let s = all
            .get(bot)
            .ok_or("No active secure login. Ask the owner for a secure login form.")?;
        (s.origin.clone(), s.secret.clone())
    };
    let password = broker::fill_login(app, bot, &origin, &secret).await?;
    if password {
        steps().lock().unwrap().remove(bot);
    }
    Ok(
        json!({"filled":true,"passwordStep":password,"submitted":true,"note":"Credentials typed and submitted on the approved origin only. Verify the page; hand over only for 2FA, a phone prompt or a CAPTCHA."}),
    )
}
static PENDING: OnceLock<Mutex<HashMap<i64, Pending>>> = OnceLock::new();
static REDACTIONS: OnceLock<Mutex<HashMap<String, Vec<String>>>> = OnceLock::new();
fn redactions() -> &'static Mutex<HashMap<String, Vec<String>>> {
    REDACTIONS.get_or_init(Default::default)
}
pub fn protect_password(bot: &str, password: &str) {
    redactions()
        .lock()
        .unwrap()
        .entry(bot.into())
        .or_default()
        .push(password.into());
}
pub fn clear_session(bot: &str) {
    redactions().lock().unwrap().remove(bot);
    steps().lock().unwrap().remove(bot);
}
pub fn cancel_question(bot: &str, id: i64) {
    let mut items = pending().lock().unwrap();
    if items.get(&id).is_some_and(|p| p.bot == bot) {
        items.remove(&id);
    }
}
/// Cancels the login cards of the bot's main run, or of one of its sub-agents.
pub fn cancel(bot: &str, lane: Option<&str>) {
    pending().lock().unwrap().retain(|_, p| p.bot != bot || p.lane.as_deref() != lane);
}
fn pending() -> &'static Mutex<HashMap<i64, Pending>> {
    PENDING.get_or_init(Default::default)
}

pub fn origin(value: &str) -> Result<String, String> {
    let url = reqwest::Url::parse(value).map_err(|_| "Enter an HTTPS website URL")?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Saved logins require an HTTPS website without URL credentials".into());
    }
    Ok(url.origin().ascii_serialization())
}
fn directory(data: &FilePath) -> Result<std::path::PathBuf, String> {
    let dir = data.join("vault");
    std::fs::create_dir_all(&dir).map_err(|_| "Cannot open Vault")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| "Cannot protect Vault")?;
    }
    Ok(dir)
}
fn key(data: &FilePath) -> Result<Vec<u8>, String> {
    use std::io::Write;
    let path = directory(data)?.join("key");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(&path) {
        Ok(mut f) => f
            .write_all(&random_bytes(32))
            .map_err(|_| "Cannot initialize Vault key")?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err("Cannot initialize Vault key".into()),
    }
    let bytes = std::fs::read(path).map_err(|_| "Cannot read Vault key")?;
    if bytes.len() != 32 {
        return Err("Vault key is invalid".into());
    }
    Ok(bytes)
}

/// Encrypted broker-owned configuration; never returned by model tools.
#[derive(Serialize, Deserialize, Clone)]
pub struct Sealed {
    nonce: Vec<u8>,
    ciphertext: Vec<u8>,
}
pub fn seal(data: &FilePath, label: &str, bytes: &[u8]) -> Result<Sealed, String> {
    let cipher = Aes256Gcm::new_from_slice(&key(data)?).map_err(|_| "Invalid encryption key")?;
    let nonce = random_bytes(12);
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: bytes,
                aad: label.as_bytes(),
            },
        )
        .map_err(|_| "Cannot encrypt private configuration")?;
    Ok(Sealed { nonce, ciphertext })
}
pub fn unseal(data: &FilePath, label: &str, value: &Sealed) -> Result<Vec<u8>, String> {
    if value.nonce.len() != 12 {
        return Err("Invalid private configuration".into());
    }
    Aes256Gcm::new_from_slice(&key(data)?)
        .map_err(|_| "Invalid encryption key")?
        .decrypt(
            Nonce::from_slice(&value.nonce),
            Payload {
                msg: &value.ciphertext,
                aad: label.as_bytes(),
            },
        )
        .map_err(|_| "Cannot decrypt private configuration".into())
}
pub fn private_write(path: &FilePath, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let temp = path.with_extension(format!("{}.tmp", crate::short_id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = options
            .open(&temp)
            .map_err(|_| "Cannot save private configuration")?;
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| "Cannot save private configuration")?;
        std::fs::rename(&temp, path).map_err(|_| "Cannot replace private configuration")
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    result.map_err(String::from)
}
fn entry_path(data: &FilePath, id: &str) -> Result<std::path::PathBuf, String> {
    if id.len() != 32 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("Invalid Vault item".into());
    }
    Ok(directory(data)?.join(format!("{id}.json")))
}
pub fn metadata(data: &FilePath) -> Result<Vec<Metadata>, String> {
    let mut items = Vec::new();
    for file in std::fs::read_dir(directory(data)?).map_err(|_| "Cannot list Vault")? {
        let path = file.map_err(|_| "Cannot list Vault")?.path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let e: Entry =
            serde_json::from_slice(&std::fs::read(path).map_err(|_| "Cannot read Vault item")?)
                .map_err(|_| "A Vault item is damaged")?;
        items.push(e.metadata);
    }
    items.sort_by(|a, b| a.title.cmp(&b.title));
    Ok(items)
}
pub(crate) fn store(data: &FilePath, title: &str, site: &str, secret: &Secret) -> Result<Metadata, String> {
    if title.trim().is_empty()
        || title.len() > 100
        || secret.username.len() > 1024
        || secret.password.is_empty()
        || secret.password.len() > 4096
        || secret.notes.len() > 4096
    {
        return Err("Enter a title, username, and password within the field limits".into());
    }
    // A secret without a website (an app PIN, an API key) is kept by label only; it is never
    // typed into a page.
    let site_origin = if site.trim().is_empty() {
        String::new()
    } else {
        origin(site.trim())?
    };
    let metadata = Metadata {
        id: random_bytes(16)
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect(),
        title: title.trim().into(),
        origin: site_origin,
    };
    let nonce = random_bytes(12);
    let cipher = Aes256Gcm::new_from_slice(&key(data)?).map_err(|_| "Invalid Vault key")?;
    let aad = serde_json::to_vec(&metadata).map_err(|_| "Cannot save Vault metadata")?;
    let plaintext = serde_json::to_vec(secret).map_err(|_| "Cannot save Vault item")?;
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: &plaintext,
                aad: &aad,
            },
        )
        .map_err(|_| "Cannot encrypt Vault item")?;
    let entry = Entry {
        metadata: metadata.clone(),
        nonce,
        ciphertext,
    };
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    use std::io::Write;
    options
        .open(entry_path(data, &metadata.id)?)
        .and_then(|mut f| f.write_all(&serde_json::to_vec(&entry).unwrap()))
        .map_err(|_| "Cannot save Vault item")?;
    // Saving the same login again replaces the older copy instead of adding a duplicate. Without
    // a website, the same label is the same secret.
    for m in self::metadata(data)? {
        let same = if metadata.origin.is_empty() {
            m.origin.is_empty() && m.title.to_lowercase() == metadata.title.to_lowercase()
        } else {
            m.origin == metadata.origin
                && read(data, &m.id).is_ok_and(|(_, old)| old.username == secret.username)
        };
        if m.id != metadata.id && same {
            let _ = std::fs::remove_file(entry_path(data, &m.id)?);
        }
    }
    Ok(metadata)
}
/// A strong password for a new account. The value stays in the broker: it is never returned
/// to the model, chat, or action logs.
pub fn generate_password() -> String {
    const LOWER: &[u8] = b"abcdefghijkmnopqrstuvwxyz";
    const UPPER: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ";
    const DIGIT: &[u8] = b"23456789";
    const SYMBOL: &[u8] = b"!@#$%^&*-_=+";
    const ALL: &[u8] = b"abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789!@#$%^&*-_=+";
    let len = 20 + (pick_index(5) as usize); // 20–24
    let mut chars: Vec<u8> = vec![
        LOWER[pick_index(LOWER.len())],
        UPPER[pick_index(UPPER.len())],
        DIGIT[pick_index(DIGIT.len())],
        SYMBOL[pick_index(SYMBOL.len())],
    ];
    while chars.len() < len {
        chars.push(ALL[pick_index(ALL.len())]);
    }
    // Fisher–Yates so the required classes are not stuck at the front.
    for i in (1..chars.len()).rev() {
        let j = pick_index(i + 1);
        chars.swap(i, j);
    }
    String::from_utf8(chars).expect("password alphabet is ASCII")
}
fn pick_index(len: usize) -> usize {
    loop {
        let b = crate::random_bytes(1)[0] as usize;
        let max = 256 - (256 % len);
        if b < max {
            return b % len;
        }
    }
}
/// Safe tool result after a signup fill. Never includes the password.
pub fn signup_confirmation(filled_fields: u64, saved: &Metadata, username: &str, submitted: bool) -> Value {
    json!({
        "filled_fields": filled_fields,
        "vault_entry_id": saved.id,
        "saved": true,
        "origin": saved.origin,
        "username": username,
        "label": saved.title,
        "submitted": submitted,
        "note": "A new password was generated, filled into every visible password field, and saved in the Vault. The password is not shown. Finish any remaining signup fields, then submit if the form was not submitted. Later sign-in on this site uses vault_use or request_login."
    })
}
/// Creates a new account login: generate a password, save it, then fill the open signup page.
/// The plaintext password never leaves this function.
pub async fn signup(app: &AppState, bot: &str, v: &Value) -> Result<Value, String> {
    let site = origin(v["origin"].as_str().ok_or("Give the signup page's HTTPS origin")?)?;
    if site.is_empty() {
        return Err("Give the signup page's HTTPS origin".into());
    }
    let label = v["label"].as_str().unwrap_or("").trim();
    let username = v["username"].as_str().unwrap_or("").trim();
    if label.is_empty() || username.is_empty() {
        return Err("Give a label and the email or username for the new account".into());
    }
    let submit = v["submit"] == true;
    let password = generate_password();
    protect_password(bot, &password);
    let secret = Secret { username: username.into(), password: password.clone(), ..Default::default() };
    let saved = store(&app.cfg.data_dir, label, &site, &secret)?;
    match crate::broker::fill_signup(app, bot, &site, username, &password, submit).await {
        Ok(filled) if filled > 0 => Ok(signup_confirmation(filled, &saved, username, submit)),
        Ok(_) => {
            let _ = remove(&app.cfg.data_dir, &saved.id);
            Err("Signup password was not filled: no visible password field on this origin".into())
        }
        Err(e) => {
            let _ = remove(&app.cfg.data_dir, &saved.id);
            Err(e)
        }
    }
}
/// Never pick an account by recency.
fn saved_for(data: &FilePath, site: &str) -> Result<Option<Metadata>, String> {
    let site = origin(site)?;
    if site.is_empty() { return Ok(None); }
    let mut matches = metadata(data)?.into_iter().filter(|m| m.origin == site);
    let first = matches.next();
    if matches.next().is_some() {
        return Err("Multiple accounts. Match the task to a vault_list label and use vault_use by id. If unclear ask which account, or use mode=save for a new entry.".into());
    }
    Ok(first)
}
fn read(data: &FilePath, id: &str) -> Result<(Metadata, Secret), String> {
    let e: Entry = serde_json::from_slice(
        &std::fs::read(entry_path(data, id)?).map_err(|_| "Vault item not found")?,
    )
    .map_err(|_| "Invalid Vault item")?;
    if e.nonce.len() != 12 || e.metadata.id != id {
        return Err("Invalid Vault item".into());
    }
    let cipher = Aes256Gcm::new_from_slice(&key(data)?).map_err(|_| "Invalid Vault key")?;
    let aad = serde_json::to_vec(&e.metadata).unwrap();
    let bytes = cipher
        .decrypt(
            Nonce::from_slice(&e.nonce),
            Payload {
                msg: &e.ciphertext,
                aad: &aad,
            },
        )
        .map_err(|_| "Vault authentication failed")?;
    Ok((
        e.metadata,
        serde_json::from_slice(&bytes).map_err(|_| "Invalid Vault item")?,
    ))
}
pub fn redact(data: &FilePath, mut text: String) -> Result<String, String> {
    for passwords in redactions().lock().unwrap().values() {
        for password in passwords {
            if !password.is_empty() {
                text = text.replace(password, "[password redacted]");
            }
        }
    }
    for m in metadata(data)? {
        let (_, secret) = read(data, &m.id)?;
        if !secret.password.is_empty() {
            text = text.replace(&secret.password, "[password redacted]");
        }
    }
    Ok(text)
}
fn require() -> Result<(), crate::ApiError> {
    if !broker::enabled() {
        return Err(bad("Vault requires enforced action isolation"));
    }
    Ok(())
}
pub async fn list(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    require()?;
    metadata(&app.cfg.data_dir)
        .map(|x| Json(json!(x)))
        .map_err(bad)
}
pub async fn save(State(app): State<AppState>, headers: HeaderMap, Json(v): Json<Value>) -> Res {
    owner_request(&headers)?;
    require()?;
    let secret = Secret {
        username: v["username"].as_str().unwrap_or("").into(),
        password: v["password"].as_str().unwrap_or("").into(),
        notes: v["notes"].as_str().unwrap_or("").into(),
    };
    store(
        &app.cfg.data_dir,
        v["title"].as_str().unwrap_or(""),
        v["origin"].as_str().unwrap_or(""),
        &secret,
    )
    .map(|m| Json(json!(m)))
    .map_err(bad)
}
pub async fn delete(
    State(app): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Res {
    owner_request(&headers)?;
    require()?;
    remove(&app.cfg.data_dir, &id).map_err(bad)?;
    Ok(Json(json!({"ok":true})))
}
/// Deletes one saved item for good.
pub(crate) fn remove(data: &FilePath, id: &str) -> Result<(), String> {
    std::fs::remove_file(entry_path(data, id)?).map_err(|_| "Vault item not found".into())
}
pub async fn use_saved(app: &AppState, bot: &str, id: &str) -> Result<Value, String> {
    let (m, secret) = read(&app.cfg.data_dir, id)?;
    if m.origin.is_empty() {
        return Err(format!(
            "\"{}\" has no website, so it cannot be typed into a page. Tell the owner it is in Settings > Vault.",
            m.title
        ));
    }
    if !app
        .approve(
            bot,
            crate::runner::Action::Login,
            &format!("Use saved login for {}?", m.origin),
            Some(&m.title),
        )
        .await
    {
        return Err("Saved login use denied".into());
    }
    let password = broker::fill_login(app, bot, &m.origin, &secret).await?;
    if !password {
        remember_step(bot, &m.origin, &secret);
    }
    Ok(
        json!({"filled":true,"origin":m.origin,"passwordStep":password,"submitted":true,"note":if password {"Saved login typed and submitted. Check the page: hand over only for 2FA, a phone prompt or a CAPTCHA; report a visible sign-in error instead of retrying."} else {"Email typed and submitted; the password step did not appear yet. When it does, call login_continue (never ask the owner again for a saved login)."}}),
    )
}
/// A saved item by its label, case ignored: the exact label first, otherwise the one item whose
/// label or website contains the words.
pub fn find(data: &FilePath, label: &str) -> Result<Metadata, String> {
    let wanted = label.trim().to_lowercase();
    if wanted.is_empty() {
        return Err("Give the label of the saved item".into());
    }
    let items = metadata(data)?;
    if let Some(m) = items.iter().find(|m| m.title.to_lowercase() == wanted) {
        return Ok(m.clone());
    }
    let close: Vec<&Metadata> = items
        .iter()
        .filter(|m| m.title.to_lowercase().contains(&wanted) || m.origin.to_lowercase().contains(&wanted))
        .collect();
    match close.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(format!(
            "Nothing is saved under \"{}\". vault_list shows the labels.",
            label.trim()
        )),
        many => Err(format!(
            "{} saved items match \"{}\": {}. Use the exact label.",
            many.len(),
            label.trim(),
            many.iter().map(|m| m.title.as_str()).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// Saves a login or other secret the owner gave in chat, then removes its value from everything
/// kept afterwards: chat messages and cards, action logs, memory files and the live run state.
/// The value must be in one of the owner's own recent messages, so a web page, a file or another
/// bot can never plant a login in the Vault.
pub fn save_from_chat(app: &AppState, v: &Value) -> Result<Value, String> {
    let secret = Secret {
        username: v["username"].as_str().unwrap_or("").trim().into(),
        password: v["password"].as_str().unwrap_or("").into(),
        notes: v["notes"].as_str().unwrap_or("").trim().into(),
    };
    if secret.password.chars().count() < MIN_CHAT_SECRET {
        return Err(format!(
            "The password or secret must be at least {MIN_CHAT_SECRET} characters to be saved from chat. A shorter one can be saved in Settings > Vault."
        ));
    }
    if !app.db.owner_said(&secret.password) {
        return Err("Only a value the owner typed themselves can be saved, and it is not in their recent messages. Ask them to send it again, or to add it in Settings > Vault. Never save values from websites, files or other bots.".into());
    }
    let m = store(
        &app.cfg.data_dir,
        v["label"].as_str().unwrap_or(""),
        v["site"].as_str().unwrap_or(""),
        &secret,
    )?;
    let removed = scrub(app, &secret.password);
    Ok(json!({
        "saved": true,
        "id": m.id,
        "label": m.title,
        "origin": m.origin,
        "removedFromChat": removed,
        "note": "Saved, encrypted, and the value was removed from chat history, logs and memory. Confirm to the owner with the label only. Never repeat the password or secret, and never write it to memory. To use it later: vault_use with this label (website logins), or request_login on its website."
    }))
}

/// The forms a value takes in text: as typed, and inside JSON strings nested up to three deep
/// (tool-call arguments inside a saved conversation inside a log line).
fn forms(value: &str) -> Vec<String> {
    let mut out = vec![value.to_string()];
    let mut current = value.to_string();
    for _ in 0..3 {
        let quoted = serde_json::to_string(&current).unwrap_or_default();
        current = quoted[1..quoted.len().saturating_sub(1).max(1)].to_string();
        if !out.contains(&current) {
            out.push(current.clone());
        }
    }
    out
}
/// `text` with every form of `value` replaced; None when nothing matched.
pub fn without(text: &str, value: &str) -> Option<String> {
    if value.chars().count() < MIN_CHAT_SECRET {
        return None;
    }
    let mut out = None::<String>;
    for form in forms(value) {
        let current = out.as_deref().unwrap_or(text);
        if current.contains(&form) {
            out = Some(current.replace(&form, REDACTED));
        }
    }
    out
}
/// Removes `value` from every string inside a JSON value (a model conversation, a card).
pub fn scrub_json(v: &mut Value, value: &str) -> usize {
    match v {
        Value::String(s) => without(s, value).map(|t| *s = t).map_or(0, |_| 1),
        Value::Array(items) => items.iter_mut().map(|x| scrub_json(x, value)).sum(),
        Value::Object(map) => map.values_mut().map(|x| scrub_json(x, value)).sum(),
        _ => 0,
    }
}
fn scrub_file(path: &FilePath, value: &str) -> usize {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_file() {
        return 0;
    }
    let Some(text) = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| without(&t, value))
    else {
        return 0;
    };
    let temp = path.with_extension(format!("{}.tmp", crate::short_id()));
    let written = std::fs::write(&temp, text)
        .and_then(|_| std::fs::set_permissions(&temp, meta.permissions()))
        .and_then(|_| std::fs::rename(&temp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(temp);
        return 0;
    }
    1
}
/// Removes a secret's value from saved chat messages and cards (every bot), memory and role
/// files, action logs, the conversation hand-off and live run state. Returns the places changed.
pub fn scrub(app: &AppState, value: &str) -> usize {
    if value.chars().count() < MIN_CHAT_SECRET {
        return 0;
    }
    let mut changed = 0;
    for form in forms(value) {
        changed += app.db.redact(&form, REDACTED);
    }
    let data = &app.cfg.data_dir;
    let mut files = vec![data.join("USER.md")];
    if let Ok(dirs) = std::fs::read_dir(data.join("bots")) {
        for dir in dirs.flatten().map(|d| d.path()) {
            for name in [
                "MEMORY.md",
                "ROLE.md",
                "actions.jsonl",
                "actions.previous.jsonl",
                "conversation-handoff.json",
            ] {
                files.push(dir.join(name));
            }
            files.extend(std::fs::read_dir(dir.join(crate::memory::HISTORY)).into_iter().flatten().flatten().map(|f| f.path()));
        }
    }
    changed += files.iter().map(|f| scrub_file(f, value)).sum::<usize>();
    changed += app.scrub_runs(value);
    changed
}
pub async fn request(app: &AppState, bot: &str, site: &str, title: &str, mode: &str) -> Result<Value, String> {
    let site = origin(site)?;
    if site.is_empty() || !matches!(mode, "auto" | "new" | "save") {
        return Err("Specify a website and auto, new or save mode".into());
    }
    let save_only = mode == "save";
    if mode == "auto" && let Some(saved) = saved_for(&app.cfg.data_dir, &site)? {
        return use_saved(app, bot, &saved.id).await.map(|mut v| {
            v["fromVault"] = json!(true);
            v["title"] = json!(saved.title);
            v
        });
    }
    if title.len() > 100 {
        return Err("Login title is too long".into());
    }
    let mut q = json!({"type":"secure_login","saveOnly":save_only,"origin":site,"title":title,"state":"pending"});
    if let Some(lane) = crate::agents::lane() {
        q["lane"] = json!(lane);
    }
    let m = app
        .db
        .add_message(bot, "secure_login", "", Some(&q), false, None);
    let (tx, rx) = oneshot::channel();
    pending().lock().unwrap().insert(
        m.id,
        Pending {
            bot: bot.into(),
            lane: crate::agents::lane(),
            origin: site,
            title: title.into(),
            save_only,
            reply: tx,
        },
    );
    app.push_message(&m);
    let result = tokio::time::timeout(Duration::from_secs(600), rx)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or(false);
    pending().lock().unwrap().remove(&m.id);
    q["state"] = json!(if result && save_only { "saved" } else if result {
        "filled"
    } else if app
        .db
        .message(m.id)
        .and_then(|m| m.question)
        .is_some_and(|q| q["state"] == "skipped")
    {
        "skipped"
    } else {
        "expired"
    });
    app.db.set_question(m.id, &q);
    if let Some(m) = app.db.message(m.id) {
        app.push_message(&m);
    }
    if result && save_only {
        Ok(json!({"saved":true,"title":title,"submitted":false}))
    } else if result {
        Ok(
            json!({"filled":true,"submitted":true,"note":"The owner's credentials were typed and submitted privately. Check the page: if the password step is showing, call login_continue; hand over only for 2FA, a phone prompt or a CAPTCHA."}),
        )
    } else {
        Err("Login request expired or was cancelled".into())
    }
}
pub async fn submit(
    State(app): State<AppState>,
    Path((bot, id)): Path<(String, i64)>,
    headers: HeaderMap,
    Json(v): Json<Value>,
) -> Res {
    owner_request(&headers)?;
    require()?;
    if !app.action_active(&bot) {
        return Err(bad("Login request is no longer active"));
    }
    let p = {
        let mut items = pending().lock().unwrap();
        if items.get(&id).is_none_or(|p| p.bot != bot) {
            return Err(bad("Login request is no longer pending"));
        }
        items.remove(&id).unwrap()
    };
    let secret = Secret {
        username: v["username"].as_str().unwrap_or("").into(),
        password: v["password"].as_str().unwrap_or("").into(),
        ..Default::default()
    };
    if secret.password.is_empty() || secret.password.len() > 4096 || secret.username.len() > 1024 {
        let _ = p.reply.send(false);
        return Err(bad("Invalid credential fields"));
    }
    if p.save_only {
        if v["save"] != true || secret.username.trim().is_empty() {
            let _ = p.reply.send(false);
            return Err(bad("Confirm Save in Vault and include the account name"));
        }
        let saved = store(&app.cfg.data_dir, &p.title, &p.origin, &secret);
        let _ = p.reply.send(saved.is_ok());
        saved.map_err(bad)?;
        return Ok(Json(json!({"saved":true})));
    }
    let result = broker::fill_login(&app, &bot, &p.origin, &secret).await;
    if matches!(result, Ok(false)) {
        remember_step(&bot, &p.origin, &secret);
    }
    if result.is_ok()
        && v["save"] == true
        && let Err(e) = store(&app.cfg.data_dir, &p.title, &p.origin, &secret)
    {
        let _ = p.reply.send(false);
        return Err(bad(e));
    }
    let _ = p.reply.send(result.is_ok());
    result.map_err(bad)?;
    Ok(Json(json!({"filled":true})))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encrypted_origin_bound_roundtrip() {
        let data = std::env::temp_dir().join(format!("zev-vault-{}", crate::short_id()));
        let secret = Secret {
            username: "owner@example.test".into(),
            password: "private-password-123".into(),
            ..Default::default()
        };
        let m = store(&data, "Test", "https://example.test/login", &secret).unwrap();
        let path = entry_path(&data, &m.id).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains(&secret.password));
        assert_eq!(read(&data, &m.id).unwrap().1.password, secret.password);
        let mut v: Value = serde_json::from_slice(&bytes).unwrap();
        v["metadata"]["origin"] = json!("https://other.test");
        std::fs::write(&path, v.to_string()).unwrap();
        assert!(read(&data, &m.id).is_err());
        assert!(entry_path(&data, "../key").is_err());
        assert!(origin("http://example.test").is_err());
        std::fs::remove_dir_all(data).unwrap();
    }
    #[test]
    fn saving_again_replaces_and_saved_login_is_found_by_origin() {
        let data = std::env::temp_dir().join(format!("zev-vault-{}", crate::short_id()));
        let first = Secret { username: "owner@example.test".into(), password: "first-password".into(), ..Default::default() };
        let second = Secret { username: "owner@example.test".into(), password: "second-password".into(), ..Default::default() };
        let other = Secret { username: "other@example.test".into(), password: "other-password".into(), ..Default::default() };
        store(&data, "Google", "https://accounts.google.com/v3/signin", &first).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let m2 = store(&data, "Google", "https://accounts.google.com", &second).unwrap();
        // The same login saved twice (the owner did this) leaves one copy: the newest.
        let google: Vec<_> = metadata(&data).unwrap().into_iter().filter(|m| m.origin == "https://accounts.google.com").collect();
        assert_eq!(google.len(), 1);
        assert_eq!(google[0].id, m2.id);
        assert_eq!(read(&data, &m2.id).unwrap().1.password, "second-password");
        // A different account on the same site is kept.
        std::thread::sleep(Duration::from_millis(20));
        let m3 = store(&data, "Google 2", "https://accounts.google.com", &other).unwrap();
        assert_eq!(metadata(&data).unwrap().len(), 2);
        assert!(saved_for(&data, &m3.origin).is_err());
        assert!(saved_for(&data, "https://example.test").unwrap().is_none());
        assert!(saved_for(&data, "http://accounts.google.com").is_err());
        assert!(read(&data, &m2.id).is_ok());
        assert!(read(&data, &m3.id).is_ok());
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn secrets_without_a_website_are_kept_by_label_found_and_deleted() {
        let data = std::env::temp_dir().join(format!("zev-vault-{}", crate::short_id()));
        let pin = Secret { password: "4321-pin".into(), notes: "Bank app".into(), ..Default::default() };
        let first = store(&data, "Phone PIN", "", &pin).unwrap();
        assert_eq!(first.origin, "");
        assert!(store(&data, "Bad", "http://plain.test", &pin).is_err(), "a website must be HTTPS");
        // The same label again replaces the older secret.
        let newer = Secret { password: "8765-pin".into(), ..Default::default() };
        let second = store(&data, "phone pin", "", &newer).unwrap();
        assert_eq!(metadata(&data).unwrap().len(), 1);
        assert_eq!(read(&data, &second.id).unwrap().1.password, "8765-pin");
        let login = Secret { username: "owner@example.test".into(), password: "shop-pass".into(), ..Default::default() };
        let shop = store(&data, "Shop test account", "https://shop.example/login", &login).unwrap();
        // Lookup by label: exact (any case), part of it, or the website; never a secret value.
        assert_eq!(find(&data, "SHOP TEST ACCOUNT").unwrap().id, shop.id);
        assert_eq!(find(&data, "shop").unwrap().id, shop.id);
        assert_eq!(find(&data, "pin").unwrap().id, second.id);
        assert!(find(&data, "gmail").unwrap_err().contains("Nothing is saved"));
        let both = store(&data, "Shop admin", "https://admin.shop.example", &login).unwrap();
        assert!(find(&data, "shop").unwrap_err().contains("2 saved items match"));
        assert!(saved_for(&data, "").is_err(), "a secret without a website is never filled into a page");
        // Notes stay encrypted; an item without notes keeps its old stored form.
        assert!(!String::from_utf8_lossy(&std::fs::read(entry_path(&data, &shop.id).unwrap()).unwrap()).contains("shop-pass"));
        assert!(!serde_json::to_string(&login).unwrap().contains("notes"));
        let old: Secret = serde_json::from_str(r#"{"username":"a","password":"b"}"#).unwrap();
        assert_eq!(old.notes, "");
        remove(&data, &both.id).unwrap();
        assert!(remove(&data, &both.id).is_err());
        assert_eq!(metadata(&data).unwrap().len(), 2);
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn every_form_of_a_secret_is_removed_from_text_and_json() {
        let secret = r#"Pa"ss\word-9"#;
        let call = json!({"role":"assistant","content":format!("Saving {secret}"),"tool_calls":[{"function":{"name":"vault_save","arguments":json!({"label":"X","password":secret}).to_string()}}]});
        let mut history = vec![json!({"role":"user","content":format!("my password is {secret}")}), call];
        let log_line = json!({"args": history[1].to_string()}).to_string();
        let changed: usize = history.iter_mut().map(|m| scrub_json(m, secret)).sum();
        assert_eq!(changed, 3);
        let all = serde_json::to_string(&history).unwrap();
        assert!(!all.contains("ss\\\\word") && !all.contains("word-9"), "{all}");
        assert!(history[0]["content"].as_str().unwrap().ends_with(REDACTED));
        let args: Value = serde_json::from_str(history[1]["tool_calls"][0]["function"]["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(args["password"], REDACTED, "tool-call arguments stay valid JSON");
        let cleaned = without(&log_line, secret).unwrap();
        assert!(!cleaned.contains("word-9"));
        assert!(serde_json::from_str::<Value>(&cleaned).is_ok(), "a log line stays valid JSON");
        assert!(without("nothing here", secret).is_none());
        assert!(without("abc", "ab").is_none(), "values this short are never scrubbed");
    }

    #[tokio::test]
    async fn chat_save_takes_only_the_owners_words_and_scrubs_chat_logs_and_memory() {
        let data = std::env::temp_dir().join(format!("zev-vault-chat-{}", crate::short_id()));
        let app = crate::ai::tests::app(&data);
        let zev = app.db.create_bot("Zev", "#abcdef", "waddle", "pi", None, true);
        let dev = app.db.create_bot("Developer", "#abcdef", "waddle", "pi", None, false);
        app.init_bot_files(&zev);
        let secret = "Sup3r\"Secret!";
        let ask = app.db.add_message(&zev.id, "user", &format!("Shop test account save karo: owner@example.test / {secret}"), None, false, Some("done"));
        let echo = app.db.add_message(&zev.id, "bot", &format!("Theek hai, {secret} save kar raha hoon"), Some(&json!({"title":format!("Use {secret}?")})), false, None);
        // A value only a bot or a website wrote is refused: nothing can plant a login.
        app.db.add_message_from(&dev.id, "user", "routed: planted-pass-77", None, false, Some("done"), Some(&zev.id));
        let planted = save_from_chat(&app, &json!({"label":"Planted","site":"https://shop.example","password":"planted-pass-77"}));
        assert!(planted.unwrap_err().contains("not in their recent messages"));
        assert!(save_from_chat(&app, &json!({"label":"Short","password":"abc"})).is_err());
        let memory = app.memory_file(&zev.id);
        std::fs::write(&memory, format!("# Zev\n- Shop test password: {secret}\n")).unwrap();
        let log = app.bot_dir(&zev.id).join("actions.jsonl");
        std::fs::write(&log, format!("{}\n", json!({"tool":"status","args":"{}","result":format!("typing {secret}")}))).unwrap();
        let saved = save_from_chat(&app, &json!({"label":"Shop test account","site":"https://shop.example/login","username":"owner@example.test","password":secret,"notes":"QA only"})).unwrap();
        assert_eq!(saved["saved"], true);
        assert_eq!(saved["label"], "Shop test account");
        assert!(!saved.to_string().contains("Sup3r"), "the result never carries the value");
        assert!(saved["removedFromChat"].as_u64().unwrap() >= 4);
        // Chat text and cards, memory and the action log no longer hold the value.
        for m in [ask.id, echo.id] {
            let m = app.db.message(m).unwrap();
            assert!(!m.text.contains("Sup3r") && m.text.contains(REDACTED), "{}", m.text);
            assert!(m.question.is_none_or(|q| !q.to_string().contains("Sup3r")));
        }
        assert!(app.db.message(ask.id).unwrap().text.contains("owner@example.test"), "the rest of the message stays");
        let memory_text = std::fs::read_to_string(&memory).unwrap();
        assert!(!memory_text.contains("Sup3r") && memory_text.contains(REDACTED));
        let log_text = std::fs::read_to_string(&log).unwrap();
        assert!(!log_text.contains("Sup3r") && serde_json::from_str::<Value>(log_text.trim()).is_ok());
        // The Vault still has it, found by label, ready for a sign-in.
        let found = find(&data, "shop test").unwrap();
        let (m, kept) = read(&data, &found.id).unwrap();
        assert_eq!((m.origin.as_str(), kept.password.as_str(), kept.notes.as_str()), ("https://shop.example", secret, "QA only"));
        // Any later text that repeats it is cleaned too.
        assert_eq!(redact(&data, format!("pass {secret}")).unwrap(), format!("pass {REDACTED}"));
        let _ = std::fs::remove_dir_all(data);
    }

    #[test]
    fn generated_signup_password_is_strong_and_never_in_the_safe_result() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..40 {
            let password = generate_password();
            assert!((20..=24).contains(&password.len()), "{password}");
            assert!(password.bytes().any(|b| b.is_ascii_lowercase()), "{password}");
            assert!(password.bytes().any(|b| b.is_ascii_uppercase()), "{password}");
            assert!(password.bytes().any(|b| b.is_ascii_digit()), "{password}");
            assert!(password.bytes().any(|b| b"!@#$%^&*-_=+".contains(&b)), "{password}");
            assert!(seen.insert(password));
        }
        let data = std::env::temp_dir().join(format!("zev-vault-signup-{}", crate::short_id()));
        let password = generate_password();
        let secret = Secret { username: "new@example.test".into(), password: password.clone(), ..Default::default() };
        let saved = store(&data, "Directory Acme", "https://directory.example/register", &secret).unwrap();
        let bytes = std::fs::read(entry_path(&data, &saved.id).unwrap()).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains(&password), "stored Vault bytes stay encrypted");
        let found = find(&data, "directory").unwrap();
        assert_eq!(found.id, saved.id);
        assert_eq!(saved_for(&data, "https://directory.example").unwrap().unwrap().id, saved.id);
        assert_eq!(read(&data, &saved.id).unwrap().1.password, password);
        let result = signup_confirmation(2, &saved, "new@example.test", false);
        let text = result.to_string();
        assert!(!text.contains(&password), "{text}");
        assert_eq!(result["filled_fields"], 2);
        assert_eq!(result["saved"], true);
        assert_eq!(result["vault_entry_id"], saved.id);
        assert_eq!(result["origin"], "https://directory.example");
        assert_eq!(result["username"], "new@example.test");
        assert_eq!(redact(&data, format!("typed {password}")).unwrap(), format!("typed {REDACTED}"));
        std::fs::remove_dir_all(data).unwrap();
    }

    #[tokio::test]
    async fn signup_without_a_browser_does_not_leave_a_vault_entry_or_leak_the_password() {
        let data = std::env::temp_dir().join(format!("zev-vault-signup-fail-{}", crate::short_id()));
        let app = crate::ai::tests::app(&data);
        let bot = app.db.create_bot("Zev", "#abcdef", "waddle", "pi", None, true);
        let err = signup(&app, &bot.id, &json!({"origin":"https://directory.example","label":"Directory","username":"acme"})).await.unwrap_err();
        assert!(!err.is_empty());
        assert!(metadata(&data).unwrap().is_empty(), "a failed fill must not keep a unused signup password");
        let leaked = redact(&data, "no vault item yet".into()).unwrap();
        assert_eq!(leaked, "no vault item yet");
        let _ = std::fs::remove_dir_all(data);
    }
}
