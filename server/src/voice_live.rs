//! Live voice typing: the browser or app streams mic audio here over a WebSocket, the server
//! relays it to Gemini Live transcription with the owner's Gemini key from Settings > APIs, and
//! each finished phrase comes back as text, then cleaned into Roman Urdu or English with the
//! same cleanup the recorded voice typing uses. The key never leaves the server.

use crate::{AppState, ai, integrations, owner_auth, owner_request, voice_typing};
use axum::{
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, mpsc};
use tokio_tungstenite::tungstenite::{self, client::IntoClientRequest};

const ENDPOINT: &str = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
/// The newest live speech model first; the one before it if the account can't use that yet.
const MODELS: [&str; 2] = ["models/gemini-transcribe-live-1", "models/gemini-3.5-transcribe-live"];
/// The languages the owner speaks, as Google's codes (ZEV_VOICE_LANGUAGES="hi-IN,en-IN"); empty
/// means automatic. For Urdu use hi-IN: Google's list has no Urdu, the two sound nearly the same
/// to a speech model, and without a hint it may take Urdu for Arabic, Farsi or Punjabi.
fn languages() -> Vec<String> {
    let set = std::env::var("ZEV_VOICE_LANGUAGES").unwrap_or_default();
    set.split(',').map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()
}
/// Gemini Live ends a session at 10 minutes. After this long the next pause moves the speech to
/// a fresh session, and at the hard limit it moves even in the middle of a sentence.
const RENEW_AFTER: Duration = Duration::from_secs(8 * 60);
const RENEW_BY: Duration = Duration::from_secs(9 * 60 + 30);
const PAUSE: Duration = Duration::from_millis(1500);
/// One dictation, over as many Gemini sessions as it needs.
const MAX_DICTATION: Duration = Duration::from_secs(60 * 60);
/// Audio since the last finished phrase, sent again when a session breaks: 60 s of 16 kHz PCM.
const KEEP_AUDIO: usize = 60 * 32_000;
/// How often in a row a session may break without any new text before the recording takes over.
const MAX_BREAKS: u32 = 4;
const MAX_FRAME: usize = 64 * 1024;
/// After the speaker taps done: wait this long with no new text before finishing.
const QUIET_AFTER_STOP: Duration = Duration::from_millis(1200);
const MAX_AFTER_STOP: Duration = Duration::from_secs(8);
/// Nothing heard yet at done: a very short message still needs its first words.
const FIRST_WORDS_WAIT: Duration = Duration::from_millis(3500);
const CLEAN_WAIT: Duration = Duration::from_secs(8);
/// Names speech models tend to mishear.
const VOCABULARY: &[&str] = &[
    "ZevBot",
    "Zev",
    "Claude",
    "DeepSeek",
    "Gemini",
    "ElevenLabs",
    "APK",
    "Android",
    "API",
    "GitHub",
    "VPS",
    "Flutter",
    "React",
    "Rust",
    "YouTube",
    "Instagram",
    "Facebook",
    "TikTok",
    "CloudPanel",
    "deploy",
    "sub-agent",
    "prompt",
];

/// The common names, the owner's websites and the words from install.json.
pub fn known_names() -> Vec<String> {
    let sites = crate::sites::all().into_iter().map(|s| s.name);
    VOCABULARY.iter().map(|w| w.to_string()).chain(sites).chain(crate::install::load().vocabulary).collect()
}

/// What to try, in order: model and language hints. ZEV_GEMINI_LIVE_MODEL goes first if set.
fn setups() -> Vec<(String, Vec<String>)> {
    let own = std::env::var("ZEV_GEMINI_LIVE_MODEL")
        .ok()
        .map(|m| m.trim().trim_start_matches("models/").to_string())
        .filter(|m| !m.is_empty())
        .map(|m| format!("models/{m}"));
    let mut out = Vec::new();
    for model in own.into_iter().chain(MODELS.map(String::from)) {
        let hinted = languages();
        if !hinted.is_empty() {
            out.push((model.clone(), hinted));
        }
        out.push((model, vec![]));
    }
    out
}

/// The owner's own names, which no speech model knows: the bots.
fn vocabulary(app: &AppState) -> Vec<String> {
    let mut words: Vec<String> = known_names();
    for bot in app.db.bots() {
        let name = bot.name.trim().to_string();
        if !name.is_empty() && name.chars().count() <= 60 && !words.contains(&name) {
            words.push(name);
        }
    }
    words.truncate(500);
    words
}

/// The first message on the Gemini Live socket: transcription only.
pub fn setup_message(model: &str, languages: &[String], words: &[String]) -> Value {
    json!({
        "setup": {
            "model": model,
            "generationConfig": { "responseModalities": ["TEXT"] },
            "inputAudioTranscription": {
                // Empty means automatic language detection.
                "languageCodes": languages,
                "customVocabulary": words,
                "mode": "VERBATIM"
            }
        }
    })
}

fn audio_message(pcm: &[u8]) -> Value {
    json!({"realtimeInput": {"audio": {"data": B64.encode(pcm), "mimeType": "audio/pcm;rate=16000"}}})
}

#[derive(Debug, PartialEq)]
pub enum Upstream {
    Ready,
    Interim(String),
    Final(String),
    Other,
}

/// Reads what Gemini sent: setup finished, a provisional phrase, or a finished one.
pub fn parse_upstream(v: &Value) -> Vec<Upstream> {
    let mut out = Vec::new();
    if v.get("setupComplete").is_some() {
        out.push(Upstream::Ready);
    }
    let content = &v["serverContent"];
    if let Some(t) = content["interimInputTranscription"]["text"].as_str() {
        out.push(Upstream::Interim(t.to_string()));
    }
    if let Some(t) = content["inputTranscription"]["text"].as_str() {
        out.push(Upstream::Final(t.to_string()));
    }
    if out.is_empty() {
        out.push(Upstream::Other);
    }
    out
}

/// Provisional text usually repeats the phrase so far; if it does not, it is a new piece.
pub fn merge_interim(pending: &str, incoming: &str) -> String {
    let p = pending.trim();
    let i = incoming.trim();
    if p.is_empty() || i.is_empty() {
        return if i.is_empty() {
            p.to_string()
        } else {
            i.to_string()
        };
    }
    let head: String = p.chars().take(3).collect();
    if i.starts_with(&head) || p.starts_with(i) {
        if p.starts_with(i) && p.len() > i.len() {
            return p.to_string();
        }
        return i.to_string();
    }
    format!("{p} {i}")
}

fn join_text(parts: impl Iterator<Item = String>) -> String {
    parts
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// GET /api/voice-live (WebSocket). Binary frames are 16 kHz mono 16-bit PCM; the text frame
/// {"type":"stop"} ends the speech. The server sends ready, interim, final, clean, done or error.
pub async fn handle(
    State(app): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if let Err(e) = owner_request(&headers) {
        return e.into_response();
    }
    // A browser always sends Origin on a WebSocket; only ZevBot's own pages may open this one.
    if owner_auth::enabled()
        && headers.contains_key(header::ORIGIN)
        && !owner_auth::same_origin(&headers)
    {
        return (StatusCode::FORBIDDEN, "Same-origin requests are required").into_response();
    }
    let key = integrations::gemini_api_key(&app.cfg.data_dir);
    ws.max_message_size(MAX_FRAME * 2)
        .on_upgrade(move |socket| session(app, socket, key))
}

type Upstreams =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The Gemini Live address; ZEV_GEMINI_LIVE_URL points it at a stand-in for local tests.
fn endpoint() -> String {
    std::env::var("ZEV_GEMINI_LIVE_URL")
        .ok()
        .filter(|u| u.starts_with("ws://127.0.0.1:") || u.starts_with("wss://"))
        .unwrap_or_else(|| ENDPOINT.to_string())
}

/// A refusal that another key or a later try won't change for this model.
fn wrong_setup(e: &str) -> bool {
    let e = e.to_ascii_lowercase();
    ["not found", "not supported", "invalid", "unsupported", "unknown name"].iter().any(|w| e.contains(w))
        && !e.contains("api key")
}

/// Opens a session with the newest model and hints this account accepts. Returns the model too.
async fn connect(key: &str, words: &[String]) -> Result<(Upstreams, String), String> {
    let mut first = None;
    for (model, languages) in setups() {
        match open(key, &setup_message(&model, &languages, words)).await {
            Ok(ws) => return Ok((ws, model.trim_start_matches("models/").to_string())),
            Err(e) => {
                eprintln!("[voice-live] {model} {languages:?}: {e}");
                let go_on = wrong_setup(&e);
                first.get_or_insert(e);
                if !go_on {
                    break;
                }
            }
        }
    }
    Err(first.unwrap_or_else(|| "Gemini Live did not start".to_string()))
}

async fn open(key: &str, setup: &Value) -> Result<Upstreams, String> {
    let mut req = endpoint().into_client_request().map_err(|e| e.to_string())?;
    let value = HeaderValue::from_str(key)
        .map_err(|_| "The Gemini key has characters a header can't hold".to_string())?;
    req.headers_mut().insert("x-goog-api-key", value);
    let (mut ws, _) = tokio::time::timeout(
        Duration::from_secs(10),
        tokio_tungstenite::connect_async(req),
    )
    .await
    .map_err(|_| "Gemini Live did not answer in time".to_string())?
    .map_err(|e| match e {
        tungstenite::Error::Http(r) => {
            format!("Gemini Live refused the connection ({})", r.status())
        }
        other => format!("Could not reach Gemini Live: {other}"),
    })?;
    ws.send(tungstenite::Message::Text(setup.to_string().into()))
    .await
    .map_err(|e| format!("Could not start Gemini Live: {e}"))?;
    let wait = async {
        while let Some(msg) = ws.next().await {
            let v = match msg {
                Ok(tungstenite::Message::Text(t)) => serde_json::from_str::<Value>(&t).ok(),
                Ok(tungstenite::Message::Binary(b)) => serde_json::from_slice::<Value>(&b).ok(),
                Ok(tungstenite::Message::Close(frame)) => {
                    let why = frame.map(|f| f.reason.to_string()).unwrap_or_default();
                    return Err(if why.is_empty() {
                        "Gemini Live closed the session".to_string()
                    } else {
                        format!("Gemini Live: {why}")
                    });
                }
                Ok(_) => None,
                Err(e) => return Err(format!("Gemini Live: {e}")),
            };
            if let Some(v) = v {
                if parse_upstream(&v).contains(&Upstream::Ready) {
                    return Ok(());
                }
                if let Some(m) = v["error"]["message"].as_str() {
                    return Err(format!("Gemini Live: {m}"));
                }
            }
        }
        Err("Gemini Live closed the session".to_string())
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .map_err(|_| "Gemini Live did not finish setup in time".to_string())??;
    Ok(ws)
}

/// ZEV_GEMINI_LIVE_RENEW_MS makes sessions short for local tests with a stand-in.
fn renew_after() -> Duration {
    std::env::var("ZEV_GEMINI_LIVE_RENEW_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map_or(RENEW_AFTER, Duration::from_millis)
}

fn renew_by() -> Duration {
    if renew_after() == RENEW_AFTER { RENEW_BY } else { renew_after() * 2 }
}

fn error(code: &str, message: &str) -> Value {
    json!({"type": "error", "code": code, "message": message})
}

/// GET /api/voice-live/check: opens and closes a session, so Settings can say whether voice
/// typing works, with which model and how fast. No audio is sent.
pub async fn check(State(app): State<AppState>, headers: HeaderMap) -> crate::Res {
    owner_request(&headers)?;
    let Some(key) = integrations::gemini_api_key(&app.cfg.data_dir) else {
        return Ok(axum::Json(json!({"ok": false, "message": "No Gemini key is saved yet, so voice typing uses the phone's or browser's own speech recognition."})));
    };
    let started = Instant::now();
    Ok(axum::Json(match connect(key.trim(), &vocabulary(&app)).await {
        Ok((mut ws, model)) => {
            let ms = started.elapsed().as_millis() as u64;
            let _ = ws.close(None).await;
            json!({"ok": true, "model": model, "ms": ms, "message": format!("Works: {model}, connected in {ms} ms.")})
        }
        Err(e) => json!({"ok": false, "message": e}),
    }))
}

/// Audio sent since the last finished phrase, so a fresh session can hear it again.
#[derive(Default)]
struct Kept {
    frames: std::collections::VecDeque<Vec<u8>>,
    bytes: usize,
}

impl Kept {
    fn add(&mut self, pcm: Vec<u8>) {
        self.bytes += pcm.len();
        self.frames.push_back(pcm);
        self.trim(KEEP_AUDIO);
    }
    /// A phrase finished: only the last half second may belong to the next one.
    fn phrase_done(&mut self) {
        self.trim(16_000);
    }
    fn trim(&mut self, most: usize) {
        while self.bytes > most {
            let Some(f) = self.frames.pop_front() else { break };
            self.bytes -= f.len();
        }
    }
}

async fn session(app: AppState, socket: WebSocket, key: Option<String>) {
    let started = Instant::now();
    let (mut client_tx, mut client_rx) = socket.split();
    let (out, mut out_rx) = mpsc::unbounded_channel::<Value>();
    let writer = tokio::spawn(async move {
        while let Some(v) = out_rx.recv().await {
            if client_tx
                .send(Message::Text(v.to_string().into()))
                .await
                .is_err()
            {
                break;
            }
        }
        let _ = client_tx.close().await;
    });

    let Some(key) = key.filter(|k| !k.trim().is_empty()) else {
        eprintln!("[voice-live] no Gemini key is saved, the device's own speech recognition is used");
        let _ = out.send(error(
            "no_key",
            "Add a Gemini key in Settings > APIs for live voice typing.",
        ));
        drop(out);
        let _ = writer.await;
        return;
    };
    let words = vocabulary(&app);
    let (upstream, model) = match connect(key.trim(), &words).await {
        Ok(u) => u,
        Err(e) => {
            let _ = out.send(error("upstream", &e));
            drop(out);
            let _ = writer.await;
            return;
        }
    };
    let _ = out.send(json!({"type": "ready", "model": model}));
    let (mut up_tx, mut up_rx) = upstream.split();

    let target = {
        let connections = ai::providers(&app.cfg.data_dir).unwrap_or_default();
        let extra = ai::extra_models(&app.cfg.data_dir);
        voice_typing::pick_cleanup_target(&connections, &extra).map(Arc::new)
    };
    let raw: Arc<Mutex<BTreeMap<u32, String>>> = Arc::default();
    let cleaned: Arc<Mutex<BTreeMap<u32, String>>> = Arc::default();
    let mut cleaners = Vec::new();
    let mut seq: u32 = 0;
    let mut pending = String::new();
    let mut stop_at: Option<Instant> = None;
    let mut last_text = Instant::now();
    let mut audio_bytes: usize = 0;
    let mut finished = false;
    let mut tick = tokio::time::interval(Duration::from_millis(200));
    let mut kept = Kept::default();
    let mut session_at = Instant::now();
    let mut sessions: u32 = 1;
    let mut breaks: u32 = 0;
    // Why the Gemini session has to be replaced; empty when it is only getting old.
    let mut renew: Option<String> = None;

    let add_final =
        |text: String, seq: &mut u32, cleaners: &mut Vec<tokio::task::JoinHandle<()>>| {
            let text = text.trim().to_string();
            if text.is_empty() {
                return;
            }
            *seq += 1;
            let n = *seq;
            let _ = out.send(json!({"type": "final", "seq": n, "text": text}));
            let raw = raw.clone();
            let cleaned = cleaned.clone();
            let out = out.clone();
            let target = target.clone();
            cleaners.push(tokio::spawn(async move {
                raw.lock().await.insert(n, text.clone());
                let clean = match target {
                    Some(t) => voice_typing::clean_text(&t, &text).await,
                    None => text.clone(),
                };
                cleaned.lock().await.insert(n, clean.clone());
                let _ = out.send(json!({"type": "clean", "seq": n, "text": clean}));
            }));
        };

    loop {
        if let Some(why) = renew.take() {
            let broke = !why.is_empty();
            if broke {
                breaks += 1;
                eprintln!("[voice-live] session {sessions} ended ({why}), starting another");
            }
            let _ = up_tx.close().await;
            // What the speaker says meanwhile waits in the device's socket.
            let mut fresh = if breaks > MAX_BREAKS { Err(why) } else { connect(key.trim(), &words).await };
            if fresh.is_err() && breaks <= MAX_BREAKS {
                tokio::time::sleep(Duration::from_millis(600)).await;
                fresh = connect(key.trim(), &words).await;
            }
            match fresh {
                Ok((ws, _)) => {
                    (up_tx, up_rx) = ws.split();
                    sessions += 1;
                    session_at = Instant::now();
                    last_text = Instant::now();
                    // The unfinished phrase is heard again from its audio.
                    pending.clear();
                    let mut lost = false;
                    for pcm in &kept.frames {
                        lost |= up_tx.send(tungstenite::Message::Text(audio_message(pcm).to_string().into())).await.is_err();
                    }
                    if stop_at.is_some() {
                        stop_at = Some(Instant::now());
                        let end = json!({"realtimeInput": {"audioStreamEnd": true}});
                        lost |= up_tx.send(tungstenite::Message::Text(end.to_string().into())).await.is_err();
                    }
                    if lost {
                        renew = Some("it did not take the audio".into());
                        continue;
                    }
                }
                Err(e) => {
                    add_final(std::mem::take(&mut pending), &mut seq, &mut cleaners);
                    if stop_at.is_none() || seq == 0 {
                        let _ = out.send(error("upstream", if e.is_empty() { "Gemini Live stopped listening." } else { &e }));
                    } else {
                        finished = true;
                    }
                    break;
                }
            }
        }
        tokio::select! {
            msg = client_rx.next() => match msg {
                Some(Ok(Message::Binary(pcm))) => {
                    if stop_at.is_some() || pcm.is_empty() || pcm.len() > MAX_FRAME {
                        continue;
                    }
                    audio_bytes += pcm.len();
                    let sent = up_tx.send(tungstenite::Message::Text(audio_message(&pcm).to_string().into())).await;
                    kept.add(pcm.to_vec());
                    if sent.is_err() {
                        renew = Some("the connection broke".into());
                    }
                }
                Some(Ok(Message::Text(t))) => {
                    let v: Value = serde_json::from_str(&t).unwrap_or_default();
                    if v["type"] == "stop" && stop_at.is_none() {
                        stop_at = Some(Instant::now());
                        last_text = Instant::now();
                        let end = json!({"realtimeInput": {"audioStreamEnd": true}});
                        let _ = up_tx.send(tungstenite::Message::Text(end.to_string().into())).await;
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => {
                    // The speaker cancelled or the page went away: nothing to deliver.
                    break;
                }
                Some(Ok(_)) => {}
            },
            msg = up_rx.next() => {
                let v = match msg {
                    Some(Ok(tungstenite::Message::Text(t))) => serde_json::from_str::<Value>(&t).ok(),
                    Some(Ok(tungstenite::Message::Binary(b))) => serde_json::from_slice::<Value>(&b).ok(),
                    Some(Ok(tungstenite::Message::Close(frame))) => {
                        let why = frame.map(|f| f.reason.to_string()).filter(|r| !r.is_empty());
                        renew = Some(why.unwrap_or_else(|| "Gemini Live closed the session".into()));
                        None
                    }
                    Some(Ok(_)) => None,
                    Some(Err(e)) => {
                        renew = Some(e.to_string());
                        None
                    }
                    None => {
                        renew = Some("Gemini Live closed the session".into());
                        None
                    }
                };
                // Closed after done with everything already heard: that is the end, not a break.
                if renew.is_some() && stop_at.is_some() && pending.is_empty() && seq > 0 {
                    finished = true;
                    break;
                }
                let Some(v) = v else { continue };
                for event in parse_upstream(&v) {
                    match event {
                        Upstream::Interim(t) => {
                            last_text = Instant::now();
                            breaks = 0;
                            pending = merge_interim(&pending, &t);
                            let _ = out.send(json!({"type": "interim", "text": pending}));
                        }
                        Upstream::Final(t) => {
                            last_text = Instant::now();
                            breaks = 0;
                            pending.clear();
                            kept.phrase_done();
                            add_final(t, &mut seq, &mut cleaners);
                        }
                        Upstream::Ready | Upstream::Other => {}
                    }
                }
            },
            _ = tick.tick() => {
                if let Some(at) = stop_at {
                    let wait = if seq == 0 { FIRST_WORDS_WAIT } else { QUIET_AFTER_STOP };
                    let quiet = pending.is_empty() && last_text.elapsed() >= wait;
                    if quiet || at.elapsed() >= MAX_AFTER_STOP {
                        add_final(std::mem::take(&mut pending), &mut seq, &mut cleaners);
                        finished = true;
                        break;
                    }
                } else if started.elapsed() >= MAX_DICTATION {
                    let _ = out.send(error("limit", "Voice typing stops after an hour."));
                    add_final(std::mem::take(&mut pending), &mut seq, &mut cleaners);
                    finished = true;
                    break;
                } else {
                    let age = session_at.elapsed();
                    let pause = pending.is_empty() && last_text.elapsed() >= PAUSE;
                    if age >= renew_by() || (age >= renew_after() && pause) {
                        renew = Some(String::new());
                    }
                }
            }
        }
    }
    let _ = up_tx.close().await;

    if finished {
        let all = async {
            for c in cleaners.drain(..) {
                let _ = c.await;
            }
        };
        let _ = tokio::time::timeout(CLEAN_WAIT, all).await;
        let raw = raw.lock().await.clone();
        let cleaned = cleaned.lock().await.clone();
        let text = join_text(
            raw.iter()
                .map(|(n, r)| cleaned.get(n).cloned().unwrap_or_else(|| r.clone())),
        );
        let raw_text = join_text(raw.into_values());
        eprintln!(
            "[voice-live] done in {}ms model={model} sessions={sessions} audio={}s segments={} raw_chars={} out_chars={}",
            started.elapsed().as_millis(),
            audio_bytes / 32_000,
            seq,
            raw_text.chars().count(),
            text.chars().count()
        );
        let _ = out.send(json!({"type": "done", "text": text, "raw": raw_text}));
    } else {
        for c in cleaners {
            c.abort();
        }
    }
    drop(out);
    let _ = writer.await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_asks_for_transcription_with_the_owners_words() {
        let words = vec!["Zev".to_string()];
        let hinted = setup_message(MODELS[0], &["hi-IN".to_string(), "en-IN".to_string()], &words);
        assert_eq!(hinted["setup"]["inputAudioTranscription"]["languageCodes"], json!(["hi-IN", "en-IN"]));
        let v = setup_message(MODELS[0], &[], &words);
        assert_eq!(v["setup"]["model"], MODELS[0]);
        assert_eq!(
            v["setup"]["inputAudioTranscription"]["languageCodes"],
            json!([])
        );
        assert!(
            v["setup"]["inputAudioTranscription"]["customVocabulary"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w == "Zev")
        );
    }

    #[test]
    fn reads_gemini_messages() {
        assert_eq!(
            parse_upstream(&json!({"setupComplete": {}})),
            vec![Upstream::Ready]
        );
        assert_eq!(
            parse_upstream(
                &json!({"serverContent": {"interimInputTranscription": {"text": "yaar"}}})
            ),
            vec![Upstream::Interim("yaar".into())]
        );
        assert_eq!(
            parse_upstream(
                &json!({"serverContent": {"inputTranscription": {"text": "yaar suno"}}})
            ),
            vec![Upstream::Final("yaar suno".into())]
        );
        assert_eq!(
            parse_upstream(&json!({"usageMetadata": {}})),
            vec![Upstream::Other]
        );
    }

    #[test]
    fn interim_text_replaces_or_grows() {
        assert_eq!(merge_interim("", "yaar"), "yaar");
        assert_eq!(merge_interim("yaar", "yaar suno"), "yaar suno");
        assert_eq!(merge_interim("yaar suno", "yaar"), "yaar suno");
        assert_eq!(merge_interim("yaar suno", "zara"), "yaar suno zara");
        assert_eq!(merge_interim("yaar", ""), "yaar");
    }

    #[test]
    fn audio_goes_as_base64_pcm() {
        let v = audio_message(&[1, 2, 3]);
        assert_eq!(
            v["realtimeInput"]["audio"]["mimeType"],
            "audio/pcm;rate=16000"
        );
        assert_eq!(v["realtimeInput"]["audio"]["data"], "AQID");
    }

    #[test]
    fn a_wrong_model_goes_on_and_a_wrong_key_does_not() {
        assert!(wrong_setup("Gemini Live: models/x is not found for API version v1beta"));
        assert!(wrong_setup("Gemini Live: Request contains an invalid argument."));
        assert!(!wrong_setup("Gemini Live: API key not valid. Please pass a valid API key."));
        assert!(!wrong_setup("Gemini Live did not answer in time"));
    }

    #[test]
    fn kept_audio_is_what_the_next_session_must_hear_again() {
        let mut k = Kept::default();
        for _ in 0..30 {
            k.add(vec![0; 3200]);
        }
        assert_eq!(k.bytes, 96_000);
        k.phrase_done();
        assert_eq!(k.bytes, 16_000);
        for _ in 0..1000 {
            k.add(vec![0; 3200]);
        }
        assert!(k.bytes <= KEEP_AUDIO && k.bytes > KEEP_AUDIO - 3200);
    }
}
