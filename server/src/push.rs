//! Encrypted Web Push for browsers, and to wake the phone app (ADR 0051). No hosted
//! notification service account.
use crate::{AppState, Res, bad, owner_request, vault};
use axum::{Json, extract::{Query, State}, http::HeaderMap};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::Duration,
};
use web_push::{ContentEncoding, SubscriptionInfo, VapidSignatureBuilder, WebPushMessageBuilder};
static LOCK: Mutex<()> = Mutex::new(());
static SENT: OnceLock<Mutex<HashSet<(PathBuf, i64)>>> = OnceLock::new();
fn key(data: &Path) -> Result<String, String> {
    let p = data.join("push-key");
    if p.exists() {
        return std::fs::read_to_string(p).map_err(|_| "Cannot read push key".into());
    }
    let value = B64.encode(crate::random_bytes(32));
    VapidSignatureBuilder::from_base64_no_sub(&value).map_err(|_| "Cannot generate push key")?;
    vault::private_write(&p, value.as_bytes())?;
    Ok(value)
}
fn subscriptions(data: &Path) -> Result<Vec<SubscriptionInfo>, String> {
    let p = data.join("push-subscriptions.json");
    if !p.exists() {
        return Ok(vec![]);
    }
    let sealed =
        serde_json::from_slice(&std::fs::read(p).map_err(|_| "Cannot read notification settings")?)
            .map_err(|_| "Invalid notification settings")?;
    serde_json::from_slice(&vault::unseal(data, "push-subscriptions", &sealed)?)
        .map_err(|_| "Invalid subscriptions".into())
}
fn save(data: &Path, items: &[SubscriptionInfo]) -> Result<(), String> {
    let sealed = vault::seal(
        data,
        "push-subscriptions",
        &serde_json::to_vec(items).map_err(|_| "Invalid subscriptions")?,
    )?;
    vault::private_write(
        &data.join("push-subscriptions.json"),
        &serde_json::to_vec(&sealed).map_err(|_| "Cannot encode subscriptions")?,
    )
}
fn validate(s: &SubscriptionInfo) -> Result<(), String> {
    let u = reqwest::Url::parse(&s.endpoint).map_err(|_| "Invalid push endpoint")?;
    let host = u.host_str().unwrap_or("");
    let known = host == "fcm.googleapis.com"
        || host == "updates.push.services.mozilla.com"
        || host.ends_with(".push.services.mozilla.com")
        || host == "web.push.apple.com"
        || host.ends_with(".push.apple.com")
        || host == "wns2-db5p.notify.windows.com"
        || host.ends_with(".notify.windows.com");
    if !known
        || u.scheme() != "https"
        || u.port().is_some_and(|p| p != 443)
        || !u.username().is_empty()
        || u.password().is_some()
        || s.endpoint.len() > 4096
        || B64.decode(&s.keys.p256dh).map_or(true, |b| b.len() != 65)
        || B64.decode(&s.keys.auth).map_or(true, |b| b.len() != 16)
    {
        return Err("Invalid browser push subscription".into());
    }
    Ok(())
}
pub async fn status(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let _g = LOCK.lock().unwrap();
    let k = key(&app.cfg.data_dir).map_err(bad)?;
    let public = VapidSignatureBuilder::from_base64_no_sub(&k)
        .map_err(|_| bad("Invalid push key"))?
        .get_public_key();
    Ok(Json(json!({"publicKey":B64.encode(public)})))
}
pub async fn subscribe(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(s): Json<SubscriptionInfo>,
) -> Res {
    owner_request(&headers)?;
    validate(&s).map_err(bad)?;
    let _g = LOCK.lock().unwrap();
    let mut all = subscriptions(&app.cfg.data_dir).map_err(bad)?;
    all.retain(|old| old.endpoint != s.endpoint);
    if all.len() >= 20 {
        return Err(bad("Remove an old device before adding another"));
    }
    all.push(s);
    save(&app.cfg.data_dir, &all).map_err(bad)?;
    Ok(Json(json!({"ok":true})))
}
pub async fn unsubscribe(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(v): Json<Value>,
) -> Res {
    owner_request(&headers)?;
    let _g = LOCK.lock().unwrap();
    let mut all = subscriptions(&app.cfg.data_dir).map_err(bad)?;
    all.retain(|s| Some(s.endpoint.as_str()) != v["endpoint"].as_str());
    save(&app.cfg.data_dir, &all).map_err(bad)?;
    Ok(Json(json!({"ok":true})))
}
pub fn revoke(data: &Path) {
    let _g = LOCK.lock().unwrap();
    let _ = save(data, &[]);
}
/// What the owner is told about a message on a phone: whether it asks something, and whether it
/// is a finished hand-off. None: nothing to tell.
fn worth_telling(m: &crate::db::Message) -> Option<(bool, bool)> {
    // Plan cards change as work goes on; they never need the owner's input.
    let question = m.role != "plan"
        && m.question.as_ref().is_some_and(|q| {
            q["picked"].is_null() && (q["state"].is_null() || q["state"] == "pending")
        });
    // A hand-off card notifies once, when the teammate's work ends.
    let task_done = m.role == "task"
        && m.question
            .as_ref()
            .is_some_and(|q| q["quiet"] != true && matches!(q["status"].as_str(), Some("done" | "failed" | "stopped")));
    let question = question && m.role != "task" && m.role != "user" && m.role != "agent";
    (question || task_done || matches!(m.role.as_str(), "bot" | "quick_reply")).then_some((question, task_done))
}

/// Message text as a notification shows it: no Markdown marks, links as their words.
fn plain(text: &str) -> String {
    let mut out: Vec<String> = vec![];
    for line in text.lines() {
        let line = line.trim_end().trim_start_matches(['#', '>']).trim_start_matches(' ');
        if line.starts_with("```") || (!line.is_empty() && line.chars().all(|c| matches!(c, '-' | '|' | ':' | ' ' | '*' | '_')) && line.len() > 2) {
            continue;
        }
        // A table row reads as its cells.
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        let row = cells.join(" · ");
        let line = if line.starts_with('|') && cells.len() > 1 { row.as_str() } else { line };
        let line = match line.strip_prefix("- ").or(line.strip_prefix("* ")) {
            Some(item) => format!("• {item}"),
            None => line.to_string(),
        };
        let mut done = String::new();
        let mut rest = line.as_str();
        while let Some(open) = rest.find('[') {
            let tail = &rest[open + 1..];
            let link = tail.find("](").and_then(|mid| tail[mid + 2..].find(')').map(|end| (mid, mid + 2 + end)));
            match link {
                Some((mid, end)) => {
                    done.push_str(rest[..open].trim_end_matches('!'));
                    done.push_str(&tail[..mid]);
                    rest = &tail[end + 1..];
                }
                None => {
                    done.push_str(&rest[..=open]);
                    rest = tail;
                }
            }
        }
        done.push_str(rest);
        out.push(done.replace("**", "").replace("__", "").replace('`', ""));
    }
    let text = out.join("\n").replace("\n\n\n", "\n\n");
    text.trim().chars().take(4000).collect()
}

/// One notification for the phone app: who, the whole message, and the files to show with it.
fn phone(bot: &crate::db::Bot, m: &crate::db::Message) -> Option<Value> {
    let (question, task_done) = worth_telling(m)?;
    let (said, list) = m.text.split_once("Attached workspace files:\n").unwrap_or((m.text.as_str(), ""));
    let files: Vec<Value> = list
        .lines()
        .filter_map(|l| serde_json::from_str::<String>(l.trim()).ok())
        .filter_map(|path| {
            let mut parts = path.strip_prefix(".zev-files/")?.splitn(4, '/');
            let (owner, direction, id, name) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
            let kind = match name.rsplit('.').next().unwrap_or("").to_lowercase().as_str() {
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" => "image",
                "mp4" | "m4v" | "mov" | "webm" | "mkv" | "3gp" => "video",
                "mp3" | "m4a" | "wav" | "ogg" | "opus" | "aac" | "flac" => "audio",
                _ => "file",
            };
            Some(json!({"name": name, "kind": kind, "url": format!("/api/bots/{owner}/files/{direction}/{id}")}))
        })
        .collect();
    let mut text = plain(said);
    if question && let Some(q) = &m.question {
        let title = plain(q["title"].as_str().or(q["text"].as_str()).unwrap_or(""));
        let detail = plain(q["detail"].as_str().unwrap_or(""));
        let options = q["options"].as_array().map(|o| o.iter().filter_map(|x| x.as_str().or(x["label"].as_str())).map(|x| format!("• {x}")).collect::<Vec<_>>().join("\n")).unwrap_or_default();
        text = [text, title, detail.chars().take(600).collect(), options].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join("\n");
    }
    if text.is_empty() && files.is_empty() {
        text = if question { "Needs your answer" } else { "New message" }.into();
    }
    Some(json!({
        "id": m.id,
        "key": if task_done { format!("{}:done", m.id) } else { m.id.to_string() },
        "botId": m.bot_id, "botName": bot.name, "color": bot.color,
        "text": text, "files": files, "asks": question, "at": m.created_at,
    }))
}

#[derive(serde::Deserialize)]
pub struct Since {
    after: Option<i64>,
    /// Only what is still unread: used to catch up after the phone was offline.
    #[serde(default)]
    missed: bool,
}

/// Notifications for the phone app's own connection: everything after message `after`.
/// The phone keeps the last id it showed, so nothing is lost while it was offline.
pub async fn recent(State(app): State<AppState>, headers: HeaderMap, Query(q): Query<Since>) -> Res {
    owner_request(&headers)?;
    let last = app.db.last_id();
    let Some(after) = q.after.filter(|a| *a <= last) else { return Ok(Json(json!({"last": last, "items": []}))) };
    let items: Vec<Value> = app
        .db
        .messages_after(after, 400)
        .iter()
        .filter_map(|m| {
            let bot = app.db.bot(&m.bot_id)?;
            if q.missed && !bot.unread {
                return None;
            }
            phone(&bot, m)
        })
        .collect();
    let skip = items.len().saturating_sub(40);
    Ok(Json(json!({"last": last, "items": items[skip..]})))
}

pub fn message(app: &crate::runner::App, m: &crate::db::Message) {
    let Some((question, task_done)) = worth_telling(m) else { return };
    let mut sent = SENT.get_or_init(Default::default).lock().unwrap();
    if !sent.insert((app.cfg.data_dir.clone(), m.id)) {
        return;
    }
    if sent.len() > 4000 {
        sent.retain(|(_, id)| *id > m.id - 2000);
    }
    let payload = json!({"title":"ZevBot","body":if question{"Your agent needs your input.".to_string()}else if task_done{crate::adapters::short(&m.text)}else{"Your agent has replied.".to_string()},"bot":m.bot_id,"id":m.id,"important":question});
    let data = app.cfg.data_dir.clone();
    tokio::spawn(async move {
        let _ = deliver(&data, &payload).await;
    });
}
async fn deliver(data: &Path, payload: &Value) -> Result<usize, String> {
    let (items, k) = {
        let _g = LOCK.lock().unwrap();
        (subscriptions(data)?, key(data)?)
    };
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| "Cannot create push client")?;
    let mut delivered = 0;
    let mut expired = vec![];
    for sub in items {
        validate(&sub)?;
        let mut signature =
            VapidSignatureBuilder::from_base64(&k, &sub).map_err(|_| "Invalid push signing key")?;
        signature.add_claim("sub", crate::env("ZEV_OWNER_ORIGIN", "https://localhost"));
        let payload = payload.to_string();
        let mut builder = WebPushMessageBuilder::new(&sub);
        // A phone that was off for the night still gets woken for what came in.
        builder.set_ttl(86_400);
        builder.set_payload(ContentEncoding::Aes128Gcm, payload.as_bytes());
        builder.set_vapid_signature(signature.build().map_err(|_| "Cannot sign push")?);
        let message = builder.build().map_err(|_| "Cannot encrypt push")?;
        let encrypted = message.payload.ok_or("Empty notification")?;
        let mut request = client
            .post(&sub.endpoint)
            .header("TTL", "86400")
            .header("Urgency", "high")
            .header("Content-Type", "application/octet-stream")
            .header("Content-Encoding", encrypted.content_encoding.to_str());
        for (name, value) in encrypted.crypto_headers {
            request = request.header(name, value);
        }
        if let Ok(response) = request.body(encrypted.content).send().await {
            if response.status().is_success() {
                delivered += 1;
            } else if matches!(response.status().as_u16(), 404 | 410) {
                expired.push(sub.endpoint);
            }
        }
    }
    if !expired.is_empty() {
        let _g = LOCK.lock().unwrap();
        let mut current = subscriptions(data)?;
        current.retain(|s| !expired.contains(&s.endpoint));
        save(data, &current)?;
    }
    Ok(delivered)
}
pub async fn test(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let count = deliver(
        &app.cfg.data_dir,
        &json!({"title":"ZevBot","body":"Notifications are working.","id":"test","important":true}),
    )
    .await
    .map_err(bad)?;
    if count == 0 {
        return Err(bad(
            "No push service accepted the test. Enable notifications on this device first.",
        ));
    }
    Ok(Json(json!({"delivered":count})))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_arbitrary_endpoints() {
        let mut s = SubscriptionInfo::new("https://127.0.0.1/", "x", "y");
        assert!(validate(&s).is_err());
        s.endpoint = "https://fcm.googleapis.com.attacker.test/push".into();
        assert!(validate(&s).is_err());
    }
    #[test]
    fn private_key_stable() {
        let p = std::env::temp_dir().join(format!("zev-push-{}", crate::short_id()));
        std::fs::create_dir_all(&p).unwrap();
        let a = key(&p).unwrap();
        assert_eq!(a, key(&p).unwrap());
        assert_eq!(
            VapidSignatureBuilder::from_base64_no_sub(&a)
                .unwrap()
                .get_public_key()
                .len(),
            65
        );
        std::fs::remove_dir_all(p).unwrap();
    }
}

#[cfg(test)]
mod phone_tests {
    use super::*;

    #[test]
    fn a_phone_gets_the_whole_message_its_files_and_waiting_questions() {
        let dir = std::env::temp_dir().join(format!("zev-phone-test-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let bot = app.db.create_bot("Writer", "#abcdef", "waddle", "pi", None, false);
        let start = app.db.last_id();
        let file = format!(".zev-files/{}/received/{}/shot one.png", bot.id, "a".repeat(32));
        app.db.add_message(&bot.id, "user", "send it", None, false, None);
        app.db.add_message(&bot.id, "agent", "worker report", None, false, None);
        app.db.add_message(&bot.id, "bot", &format!("## Done\n**Ready**, see [the page](https://example.com)\nAttached workspace files:\n{}", json!(file)), None, false, None);
        app.db.add_message(&bot.id, "approval", "", Some(&json!({"title":"Deploy?","state":"pending"})), false, None);
        app.db.add_message(&bot.id, "approval", "", Some(&json!({"title":"Old","state":"approved"})), false, None);
        let items: Vec<Value> = app.db.messages_after(start, 50).iter().filter_map(|m| phone(&bot, m)).collect();
        assert_eq!(items.len(), 2, "{items:?}");
        assert_eq!(items[0]["text"], "Done\nReady, see the page");
        assert_eq!(items[0]["files"][0]["kind"], "image");
        assert_eq!(items[0]["files"][0]["url"], format!("/api/bots/{}/files/received/{}", bot.id, "a".repeat(32)));
        assert_eq!(items[1]["text"], "Deploy?");
        assert_eq!(items[1]["asks"], true);
        let _ = std::fs::remove_dir_all(dir);
    }
}
