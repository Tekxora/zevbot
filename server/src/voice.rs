//! Word timings for voice audio, so bots know which word is spoken at which second.
//!
//! Three ways in, all through the owner's ElevenLabs key (Settings > APIs):
//! - `voice_generate`: text to speech with timestamps; the voice and its timings come together.
//! - `voice_transcribe`: an audio or video file the owner gave (or any file in /outputs). With the
//!   script it is force-aligned (exact words, exact spelling, e.g. Roman Urdu); without it,
//!   speech-to-text (Scribe) writes the words and their times (Urdu, Hindi, English, mixed).
//! - `voice_timings` / `voice_captions`: read the saved words, find a phrase, list sentences for
//!   cuts, and write SRT captions for any part of the audio, shifted to where it sits in the video.
//!
//! Timings are saved in the `voice_timings` table and as files next to the audio
//! (`/outputs/voice/<name>/timings.json`, `captions.srt`, `words.srt`). A Content Studio video
//! linked to a timing (`content_videos.timing_id`) gets accurate cuts and burned captions in
//! `content_render_reel`.

use crate::db::{Bot, now};
use crate::{AppState, runner::Action};
use base64::Engine;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::Read;
use std::time::Duration;

const API: &str = "https://api.elevenlabs.io";
#[cfg(test)]
static API_OVERRIDE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

fn api() -> String {
    #[cfg(test)]
    if let Some(a) = API_OVERRIDE.lock().unwrap().clone() {
        return a;
    }
    API.to_string()
}
/// Largest file sent for transcription. Bigger videos: extract the audio with ffmpeg first.
const MAX_UPLOAD: u64 = 200 * 1024 * 1024;
const MAX_TTS_CHARS: usize = 5_000;
const NO_KEY: &str = "ElevenLabs key is not saved. Ask the owner to add it in Settings > APIs (ElevenLabs), then try again.";

pub fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS voice_timings (
           id TEXT PRIMARY KEY,
           bot_id TEXT NOT NULL DEFAULT '',
           name TEXT NOT NULL,
           kind TEXT NOT NULL,
           audio TEXT NOT NULL DEFAULT '',
           language TEXT NOT NULL DEFAULT '',
           duration_sec REAL,
           text TEXT NOT NULL DEFAULT '',
           words_json TEXT NOT NULL DEFAULT '[]',
           video_id TEXT,
           created_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS voice_timings_created ON voice_timings(created_at DESC);
         CREATE INDEX IF NOT EXISTS voice_timings_video ON voice_timings(video_id);",
    )
}

/// One spoken word with its start and end in seconds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub text: String,
    pub start: f64,
    pub end: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
}

/// One caption or sentence: a run of words.
#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

fn r3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Words from ElevenLabs text-to-speech character alignment: characters between spaces form a word.
pub fn words_from_chars(chars: &[String], starts: &[f64], ends: &[f64]) -> Vec<Word> {
    let mut out = Vec::new();
    let mut cur: Option<Word> = None;
    for (i, ch) in chars.iter().enumerate() {
        let (Some(&s), Some(&e)) = (starts.get(i), ends.get(i)) else { break };
        if ch.trim().is_empty() {
            if let Some(w) = cur.take() {
                out.push(w);
            }
            continue;
        }
        match cur.as_mut() {
            Some(w) => {
                w.text.push_str(ch);
                w.end = r3(e.max(w.end));
            }
            None => cur = Some(Word { text: ch.clone(), start: r3(s), end: r3(e.max(s)), speaker: None }),
        }
    }
    out.extend(cur);
    out
}

/// Words from a speech-to-text or forced-alignment answer (`words: [{text, start, end, type?}]`).
pub fn words_from_api(v: &Value) -> Vec<Word> {
    let Some(list) = v["words"].as_array() else { return Vec::new() };
    list.iter()
        .filter(|w| matches!(w["type"].as_str(), None | Some("word")))
        .filter_map(|w| {
            let text = w["text"].as_str()?.trim();
            let start = w["start"].as_f64()?;
            let end = w["end"].as_f64().unwrap_or(start);
            (!text.is_empty()).then(|| Word {
                text: text.to_string(),
                start: r3(start),
                end: r3(end.max(start)),
                speaker: w["speaker_id"].as_str().map(String::from),
            })
        })
        .collect()
}

/// How captions are grouped.
#[derive(Clone, Copy, Debug)]
pub struct CueOpts {
    pub max_words: usize,
    pub max_chars: usize,
    pub max_sec: f64,
    pub gap_sec: f64,
}

impl CueOpts {
    pub const CAPTIONS: CueOpts = CueOpts { max_words: 6, max_chars: 32, max_sec: 3.0, gap_sec: 0.6 };
    pub const WORDS: CueOpts = CueOpts { max_words: 1, max_chars: 40, max_sec: 3.0, gap_sec: 0.6 };
    pub const SENTENCES: CueOpts = CueOpts { max_words: 60, max_chars: 400, max_sec: 30.0, gap_sec: 0.8 };
}

fn ends_sentence(t: &str) -> bool {
    t.ends_with(['.', '!', '?', '۔', '؟', '…', '।'])
}

/// Groups words into captions or sentences: a new cue starts after sentence punctuation, at a
/// pause, or when the cue would grow past its word, character or time limit.
pub fn cues(words: &[Word], o: CueOpts) -> Vec<Cue> {
    let mut out: Vec<Cue> = Vec::new();
    let mut cur: Vec<&Word> = Vec::new();
    let flush = |cur: &mut Vec<&Word>, out: &mut Vec<Cue>| {
        if let (Some(f), Some(l)) = (cur.first(), cur.last()) {
            let text = cur.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            out.push(Cue { start: f.start, end: l.end, text });
        }
        cur.clear();
    };
    for w in words {
        if let (Some(f), Some(l)) = (cur.first(), cur.last()) {
            let chars: usize = cur.iter().map(|x| x.text.chars().count() + 1).sum::<usize>() + w.text.chars().count();
            if cur.len() >= o.max_words.max(1)
                || chars > o.max_chars
                || w.start - l.end > o.gap_sec
                || w.end - f.start > o.max_sec
            {
                flush(&mut cur, &mut out);
            }
        }
        cur.push(w);
        if ends_sentence(&w.text) {
            flush(&mut cur, &mut out);
        }
    }
    flush(&mut cur, &mut out);
    // Very short cues flash; keep each on screen at least 0.35 s without running into the next.
    for i in 0..out.len() {
        let next = out.get(i + 1).map(|c| c.start).unwrap_or(f64::MAX);
        if out[i].end - out[i].start < 0.35 {
            out[i].end = r3((out[i].start + 0.35).min(next));
        }
    }
    out
}

fn srt_time(t: f64) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

/// Breaks a caption over two lines near its middle when it is longer than `line`.
fn two_lines(text: &str, line: usize) -> String {
    if text.chars().count() <= line {
        return text.to_string();
    }
    let parts: Vec<&str> = text.split(' ').collect();
    let total = text.chars().count();
    let mut best = (usize::MAX, 0);
    let mut len = 0;
    for (i, p) in parts.iter().enumerate().take(parts.len().saturating_sub(1)) {
        len += p.chars().count() + usize::from(i > 0);
        let d = len.abs_diff(total - len);
        if d < best.0 {
            best = (d, i + 1);
        }
    }
    if best.1 == 0 {
        return text.to_string();
    }
    format!("{}\n{}", parts[..best.1].join(" "), parts[best.1..].join(" "))
}

/// SRT text for cues, each moved by `offset` seconds (cues that would start before 0 are dropped).
pub fn srt(cues: &[Cue], offset: f64, line: usize) -> String {
    let mut out = String::new();
    let mut n = 0;
    for c in cues {
        let (s, e) = (c.start + offset, c.end + offset);
        if e <= 0.0 {
            continue;
        }
        n += 1;
        out.push_str(&format!("{n}\n{} --> {}\n{}\n\n", srt_time(s), srt_time(e), two_lines(&c.text, line)));
    }
    out
}

/// The words inside [from, to], shifted so `from` becomes 0: the words of one cut.
pub fn window(words: &[Word], from: f64, to: f64) -> Vec<Word> {
    words
        .iter()
        .filter(|w| w.start >= from - 0.05 && w.end <= to + 0.05)
        .map(|w| Word { start: r3((w.start - from).max(0.0)), end: r3((w.end - from).max(0.0)), ..w.clone() })
        .collect()
}

/// Moves a cut that falls inside a word to that word's edge, so no word is cut in half.
pub fn snap_cut(words: &[Word], start: Option<f64>, end: Option<f64>) -> (Option<f64>, Option<f64>) {
    let s = start.map(|s| words.iter().find(|w| w.start < s && s < w.end).map_or(s, |w| w.start));
    let e = end.map(|e| words.iter().find(|w| w.start < e && e < w.end).map_or(e, |w| w.end));
    (s, e)
}

fn norm(t: &str) -> String {
    t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Every place a phrase is spoken: its start and end and the words found.
pub fn find(words: &[Word], phrase: &str) -> Vec<Value> {
    let q: Vec<String> = phrase.split_whitespace().map(norm).filter(|t| !t.is_empty()).collect();
    if q.is_empty() {
        return Vec::new();
    }
    let n: Vec<String> = words.iter().map(|w| norm(&w.text)).collect();
    let mut hits = Vec::new();
    for i in 0..n.len() {
        let ok = if q.len() == 1 {
            n[i] == q[0] || (q[0].chars().count() >= 4 && n[i].contains(&q[0]))
        } else {
            i + q.len() <= n.len() && q.iter().enumerate().all(|(j, t)| &n[i + j] == t)
        };
        if ok {
            let last = &words[i + q.len() - 1];
            let text = words[i..i + q.len()].iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            hits.push(json!({"start": words[i].start, "end": last.end, "text": text}));
            if hits.len() >= 50 {
                break;
            }
        }
    }
    hits
}

fn cue_json(c: &[Cue]) -> Vec<Value> {
    c.iter().map(|c| json!({"start": c.start, "end": c.end, "text": c.text})).collect()
}

/// A short, readable picture of the timings for the model: the first words and sentences.
fn summary(words: &[Word]) -> Value {
    let sentences = cues(words, CueOpts::SENTENCES);
    json!({
        "words": words.len(),
        "durationSec": words.last().map(|w| w.end),
        "firstWords": words.iter().take(15).map(|w| format!("{:.2}-{:.2} {}", w.start, w.end, w.text)).collect::<Vec<_>>(),
        "sentences": cue_json(&sentences.into_iter().take(12).collect::<Vec<_>>()),
    })
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 48 {
            break;
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() { format!("voice-{}", crate::short_id()) } else { out }
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|_| "HTTP client unavailable".into())
}

pub(crate) fn api_error(status: reqwest::StatusCode, body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let msg = v["detail"]["message"]
        .as_str()
        .or(v["detail"].as_str())
        .or(v["detail"][0]["msg"].as_str())
        .or(v["message"].as_str())
        .map(String::from)
        .unwrap_or_else(|| body.chars().take(300).collect());
    match status.as_u16() {
        401 => format!("ElevenLabs refused the key (401): {msg}. The owner can check it in Settings > APIs."),
        402 | 429 if msg.to_lowercase().contains("quota") || msg.to_lowercase().contains("credit") => {
            format!("ElevenLabs credits ran out: {msg}")
        }
        _ => format!("ElevenLabs error {}: {msg}", status.as_u16()),
    }
}

fn content_type(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" | "aac" => "audio/mp4",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "webm" => "video/webm",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        _ => "application/octet-stream",
    }
}

/// A multipart/form-data body with text fields and one file.
pub(crate) fn multipart(fields: &[(&str, String)], file_name: &str, file: &[u8]) -> (String, Vec<u8>) {
    let boundary = format!("zev-{}{}", crate::short_id(), crate::short_id());
    let mut body = Vec::with_capacity(file.len() + 1024);
    for (k, v) in fields {
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
    }
    let safe: String = file_name.chars().filter(|c| !matches!(c, '"' | '\r' | '\n' | '\\')).collect();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{safe}\"\r\nContent-Type: {}\r\n\r\n",
            content_type(&safe)
        )
        .as_bytes(),
    );
    body.extend_from_slice(file);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

struct Saved {
    id: String,
    dir: String,
}

/// Writes timings.json, captions.srt and words.srt next to the audio and saves the row.
#[allow(clippy::too_many_arguments)]
fn save(
    app: &AppState,
    bot: &Bot,
    name: &str,
    kind: &str,
    audio: &str,
    language: &str,
    text: &str,
    words: &[Word],
    video_id: Option<&str>,
) -> Result<Saved, String> {
    let id = format!("vt_{}{}", crate::short_id(), crate::short_id());
    let dir = format!("voice/{name}");
    let duration = words.last().map(|w| w.end);
    let timings = json!({
        "id": id, "name": name, "kind": kind, "audio": audio, "language": language,
        "durationSec": duration, "text": text, "words": words,
    });
    let pretty = serde_json::to_vec_pretty(&timings).map_err(|_| "Cannot write timings")?;
    crate::broker_files::replace_scratch(app, &bot.id, &format!("{dir}/timings.json"), &pretty)?;
    crate::broker_files::replace_scratch(app, &bot.id, &format!("{dir}/captions.srt"), srt(&cues(words, CueOpts::CAPTIONS), 0.0, 18).as_bytes())?;
    crate::broker_files::replace_scratch(app, &bot.id, &format!("{dir}/words.srt"), srt(&cues(words, CueOpts::WORDS), 0.0, 40).as_bytes())?;
    let words_json = serde_json::to_string(words).map_err(|_| "Cannot write timings")?;
    let c = app.db.conn();
    c.execute(
        "INSERT INTO voice_timings (id, bot_id, name, kind, audio, language, duration_sec, text, words_json, video_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![id, bot.id, name, kind, audio, language, duration, text, words_json, video_id, now()],
    )
    .map_err(|_| "Cannot save timings")?;
    if let Some(vid) = video_id {
        link_video(&c, vid, &id, text, duration)?;
    }
    Ok(Saved { id, dir })
}

/// Links a Content Studio video to its timings: transcript text, timing id and length.
pub fn link_video(c: &Connection, video_id: &str, timing_id: &str, text: &str, duration: Option<f64>) -> Result<(), String> {
    let n = c
        .execute(
            "UPDATE content_videos SET transcript_text = ?1, timing_id = ?2, duration_sec = COALESCE(duration_sec, ?3), updated_at = ?4 WHERE id = ?5",
            params![text.chars().take(50_000).collect::<String>(), timing_id, duration, now(), video_id],
        )
        .map_err(|_| "Cannot link the video")?;
    if n == 0 {
        return Err(format!("Content video {video_id} not found; timings were saved, link them later with voice_timings"));
    }
    let _ = c.execute("UPDATE voice_timings SET video_id = ?1 WHERE id = ?2", params![video_id, timing_id]);
    Ok(())
}

/// The saved words of a timing row.
pub fn load_words(c: &Connection, id: &str) -> Option<Vec<Word>> {
    let s: String = c
        .query_row("SELECT words_json FROM voice_timings WHERE id = ?1", [id], |r| r.get(0))
        .optional()
        .ok()??;
    serde_json::from_str(&s).ok()
}

/// The words of a Content Studio video, when it has timings.
pub fn video_words(c: &Connection, video_id: &str) -> Option<Vec<Word>> {
    let tid: Option<String> = c
        .query_row("SELECT timing_id FROM content_videos WHERE id = ?1", [video_id], |r| r.get(0))
        .optional()
        .ok()??;
    load_words(c, &tid?)
}

struct Row {
    id: String,
    name: String,
    kind: String,
    audio: String,
    language: String,
    duration: Option<f64>,
    text: String,
    words: Vec<Word>,
    video_id: Option<String>,
}

fn find_row(c: &Connection, v: &Value) -> Result<Row, String> {
    let (sql, key) = if let Some(id) = v["id"].as_str().filter(|s| !s.is_empty()) {
        ("SELECT * FROM voice_timings WHERE id = ?1", id.to_string())
    } else if let Some(vid) = v["videoId"].as_str().filter(|s| !s.is_empty()) {
        ("SELECT * FROM voice_timings WHERE video_id = ?1 ORDER BY created_at DESC LIMIT 1", vid.to_string())
    } else if let Some(n) = v["name"].as_str().filter(|s| !s.is_empty()) {
        ("SELECT * FROM voice_timings WHERE name = ?1 ORDER BY created_at DESC LIMIT 1", slug(n))
    } else {
        return Err("Give id, name or videoId".into());
    };
    c.query_row(sql, [&key], |r| {
        Ok(Row {
            id: r.get("id")?,
            name: r.get("name")?,
            kind: r.get("kind")?,
            audio: r.get("audio")?,
            language: r.get("language")?,
            duration: r.get("duration_sec")?,
            text: r.get("text")?,
            words: serde_json::from_str(&r.get::<_, String>("words_json")?).unwrap_or_default(),
            video_id: r.get("video_id")?,
        })
    })
    .optional()
    .map_err(|_| "Cannot read timings".to_string())?
    .ok_or_else(|| "No saved timings match. Call voice_timings with no arguments to list them.".into())
}

fn list(c: &Connection) -> Value {
    let mut st = match c.prepare(
        "SELECT id, name, kind, audio, duration_sec, video_id, created_at, json_array_length(words_json) FROM voice_timings ORDER BY created_at DESC LIMIT 20",
    ) {
        Ok(s) => s,
        Err(_) => return json!({"timings": []}),
    };
    let rows: Vec<Value> = st
        .query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "kind": r.get::<_, String>(2)?,
                "audio": r.get::<_, String>(3)?, "durationSec": r.get::<_, Option<f64>>(4)?,
                "videoId": r.get::<_, Option<String>>(5)?, "createdAt": r.get::<_, i64>(6)?,
                "words": r.get::<_, Option<i64>>(7)?,
            }))
        })
        .map(|it| it.filter_map(Result::ok).collect())
        .unwrap_or_default();
    json!({ "timings": rows })
}

fn num(v: &Value, k: &str) -> Option<f64> {
    v[k].as_f64().filter(|x| x.is_finite() && *x >= 0.0)
}

/// Reads a file the model names (workspace `path`, or `source` in /outputs) up to MAX_UPLOAD.
async fn read_media(app: &AppState, bot: &Bot, v: &Value) -> Result<(String, String, Vec<u8>), String> {
    let (name, scratch) = match (v["path"].as_str(), v["source"].as_str()) {
        (Some(p), None) => (p.trim_start_matches("/workspace/").to_string(), false),
        (None, Some(s)) => (s.trim_start_matches("/outputs/").to_string(), true),
        _ => return Err("Give either path (workspace file, e.g. a file the owner sent) or source (a file in /outputs)".into()),
    };
    let _ = crate::storage::ensure_named_local(app, &bot.id, &name, scratch).await;
    let (file, len) = crate::broker_files::open_named(app, &bot.id, &name, scratch)?;
    if len > MAX_UPLOAD {
        return Err("The file is over 200 MB. Extract the audio first: ffmpeg -i in.mp4 -vn -ac 1 -ar 16000 -b:a 64k voice.mp3, then transcribe voice.mp3".into());
    }
    if len < 1_000 {
        return Err("The file is too small to hold speech".into());
    }
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(MAX_UPLOAD + 1).read_to_end(&mut bytes).map_err(|_| "Cannot read the file")?;
    let shown = if scratch { format!("/outputs/{name}") } else { name.clone() };
    Ok((name, shown, bytes))
}

async fn generate(app: &AppState, bot: &Bot, v: &Value) -> Result<Value, String> {
    let text = v["text"].as_str().map(str::trim).filter(|t| !t.is_empty()).ok_or("Give the text to speak")?;
    if text.chars().count() > MAX_TTS_CHARS {
        return Err(format!("Keep one voiceover under {MAX_TTS_CHARS} characters; split longer scripts into parts"));
    }
    let voice = v["voiceId"].as_str().map(str::trim).unwrap_or("");
    if voice.is_empty() || voice.len() > 64 || !voice.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("Give voiceId (the ElevenLabs voice id, letters and digits)".into());
    }
    let model = v["modelId"].as_str().filter(|m| !m.is_empty() && m.len() < 64).unwrap_or("eleven_multilingual_v2");
    let key = crate::integrations::elevenlabs_api_key(&app.cfg.data_dir).ok_or(NO_KEY)?;
    let name = slug(v["name"].as_str().unwrap_or(""));
    let preview: String = text.chars().take(160).collect();
    if !app.approve(&bot.id, Action::App, "Make an ElevenLabs voiceover (uses ElevenLabs credits)?", Some(&preview)).await {
        return Err("Voiceover denied".into());
    }
    let mut body = json!({ "text": text, "model_id": model });
    if let Some(l) = v["languageCode"].as_str().filter(|l| !l.is_empty() && !model.contains("multilingual_v2")) {
        body["language_code"] = json!(l);
    }
    if v["voiceSettings"].is_object() {
        body["voice_settings"] = v["voiceSettings"].clone();
    }
    let res = client()?
        .post(format!("{}/v1/text-to-speech/{voice}/with-timestamps?output_format=mp3_44100_128", api()))
        .header("xi-api-key", key)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("ElevenLabs could not be reached: {e}"))?;
    let status = res.status();
    let raw = res.text().await.map_err(|_| "ElevenLabs answer was cut off")?;
    if !status.is_success() {
        return Err(api_error(status, &raw));
    }
    let out: Value = serde_json::from_str(&raw).map_err(|_| "ElevenLabs answer was not JSON")?;
    let audio = base64::engine::general_purpose::STANDARD
        .decode(out["audio_base64"].as_str().unwrap_or(""))
        .map_err(|_| "ElevenLabs sent no audio")?;
    if audio.is_empty() {
        return Err("ElevenLabs sent no audio".into());
    }
    let words = tts_words(&out);
    let dir = format!("voice/{name}");
    crate::broker_files::replace_scratch(app, &bot.id, &format!("{dir}/voice.mp3"), &audio)?;
    let audio_path = format!("/outputs/{dir}/voice.mp3");
    let saved = save(app, bot, &name, "tts", &audio_path, v["languageCode"].as_str().unwrap_or(""), text, &words, v["videoId"].as_str())?;
    Ok(result(&saved, &audio_path, &words, "Voice and word timings saved. Use voice_captions for captions at the right offset, voice_timings to find when a word is spoken."))
}

/// Words from a text-to-speech answer: the alignment of the text as given, else the normalized one.
pub fn tts_words(out: &Value) -> Vec<Word> {
    for key in ["alignment", "normalized_alignment"] {
        let a = &out[key];
        let chars: Vec<String> = a["characters"].as_array().map(|x| x.iter().filter_map(|c| c.as_str().map(String::from)).collect()).unwrap_or_default();
        let starts: Vec<f64> = a["character_start_times_seconds"].as_array().map(|x| x.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
        let ends: Vec<f64> = a["character_end_times_seconds"].as_array().map(|x| x.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
        let words = words_from_chars(&chars, &starts, &ends);
        if !words.is_empty() {
            return words;
        }
    }
    Vec::new()
}

fn result(saved: &Saved, audio: &str, words: &[Word], note: &str) -> Value {
    json!({
        "id": saved.id,
        "audio": audio,
        "timings": format!("/outputs/{}/timings.json", saved.dir),
        "captions": format!("/outputs/{}/captions.srt", saved.dir),
        "wordCaptions": format!("/outputs/{}/words.srt", saved.dir),
        "summary": summary(words),
        "note": note,
    })
}

pub(crate) fn resolve_elevenlabs_key(data_dir: &std::path::Path) -> Option<String> {
    if let Some(k) = crate::integrations::elevenlabs_api_key(data_dir) {
        return Some(k);
    }
    for var in ["ZEV_ELEVENLABS_API_KEY", "XI_API_KEY"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

async fn resolve_media_host_path(app: &AppState, bot: &Bot, v: &Value) -> Result<(String, String, std::path::PathBuf), String> {
    let (name, scratch) = match (v["path"].as_str(), v["source"].as_str()) {
        (Some(p), None) => {
            if let Some(rel) = p.strip_prefix("/outputs/") {
                (rel.to_string(), true)
            } else {
                (p.trim_start_matches("/workspace/").to_string(), false)
            }
        }
        (None, Some(s)) => (s.trim_start_matches("/outputs/").to_string(), true),
        _ => return Err("Give either path (workspace file) or source (a file in /outputs)".into()),
    };
    let _ = crate::storage::ensure_named_local(app, &bot.id, &name, scratch).await;
    let host = crate::broker_files::resolve_named(app, &bot.id, &name, scratch)?;
    if !host.is_file() {
        return Err("Audio/video file not found".into());
    }
    let shown = if scratch { format!("/outputs/{name}") } else { name.clone() };
    Ok((name, shown, host))
}

/// Parses JSON emitted by local Whisper fallback: {"language": "...", "text": "...", "words": [{"text": "...", "start": 0.1, "end": 0.4}]}
pub fn parse_local_whisper_json(raw: &str) -> Result<(String, String, Vec<Word>), String> {
    let line = raw
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{'))
        .ok_or("Local Whisper returned no JSON output")?;
    let v: Value = serde_json::from_str(line).map_err(|e| format!("Invalid local Whisper JSON: {e}"))?;
    if let Some(err) = v["error"].as_str() {
        return Err(format!("Local Whisper error: {err}"));
    }
    let language = v["language"].as_str().unwrap_or("").to_string();
    let text = v["text"].as_str().unwrap_or("").trim().to_string();
    let mut words = Vec::new();
    if let Some(arr) = v["words"].as_array() {
        for w in arr {
            let t = w["text"].as_str().or_else(|| w["word"].as_str()).unwrap_or("").trim();
            let st = w["start"].as_f64();
            let en = w["end"].as_f64();
            if !t.is_empty() {
                if let (Some(s), Some(e)) = (st, en) {
                    words.push(Word { text: t.to_string(), start: s, end: e.max(s), speaker: None });
                }
            }
        }
    }
    if words.is_empty() {
        return Err("Local Whisper found no speech words in this file".into());
    }
    Ok((language, text, words))
}

fn whisper_python_candidates() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(p) = std::env::var("ZEV_WHISPER_PYTHON") {
        if !p.trim().is_empty() {
            out.push(p.trim().to_string());
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        out.push(format!("{home}/.local/whisper-venv/bin/python3"));
    }
    out.push("/opt/zev-runtime/bin/python3".into());
    out.push("python3".into());
    out
}

const LOCAL_WHISPER_SCRIPT: &str = r#"
import json, os, subprocess, sys
audio_path = sys.argv[1]
lang = sys.argv[2] if len(sys.argv) > 2 and sys.argv[2] else None
model_name = os.environ.get("ZEV_WHISPER_MODEL", "small.en" if lang == "en" else "base")
try:
    import numpy as np
    from faster_whisper import WhisperModel
    p = subprocess.run(
        ["ffmpeg", "-nostdin", "-v", "error", "-i", audio_path, "-ac", "1", "-ar", "16000", "-f", "s16le", "-"],
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True
    )
    pcm = np.frombuffer(p.stdout, dtype=np.int16).astype(np.float32) / 32768.0
    model = WhisperModel(model_name, device="cpu", compute_type="int8")
    segs, info = model.transcribe(pcm, word_timestamps=True, language=lang)
    words = []
    texts = []
    for s in segs:
        if s.text:
            texts.append(s.text.strip())
        for w in (s.words or []):
            wt = (w.word or "").strip()
            if wt:
                words.append({"text": wt, "start": round(float(w.start), 3), "end": round(float(w.end), 3)})
    print(json.dumps({"language": getattr(info, "language", lang or ""), "text": " ".join(texts), "words": words}))
except ImportError:
    try:
        import whisper
        m = whisper.load_model(model_name)
        res = m.transcribe(audio_path, word_timestamps=True, language=lang)
        words = []
        for s in res.get("segments", []):
            for w in s.get("words", []):
                wt = (w.get("word") or "").strip()
                if wt:
                    words.append({"text": wt, "start": round(float(w["start"]), 3), "end": round(float(w["end"]), 3)})
        print(json.dumps({"language": res.get("language", lang or ""), "text": (res.get("text") or "").strip(), "words": words}))
    except Exception as e:
        print(json.dumps({"error": f"No local whisper package (faster-whisper/openai-whisper): {e}"}))
        sys.exit(2)
except Exception as e:
    print(json.dumps({"error": str(e)}))
    sys.exit(1)
"#;

pub(crate) async fn local_transcribe_whisper(host_path: &std::path::Path, lang: Option<&str>) -> Result<(String, String, Vec<Word>), String> {
    let mut last_err = String::from("No local Python with faster-whisper or openai-whisper found");
    for py in whisper_python_candidates() {
        if py.starts_with('/') && !std::path::Path::new(&py).is_file() {
            continue;
        }
        let out = tokio::process::Command::new(&py)
            .args(["-c", LOCAL_WHISPER_SCRIPT])
            .arg(host_path)
            .arg(lang.unwrap_or(""))
            .output()
            .await;
        match out {
            Ok(o) => {
                let stdout = String::from_utf8_lossy(&o.stdout);
                if o.status.success() {
                    return parse_local_whisper_json(&stdout);
                }
                if let Err(e) = parse_local_whisper_json(&stdout) {
                    last_err = format!("{py}: {e}");
                } else {
                    last_err = format!("{py}: {}", String::from_utf8_lossy(&o.stderr).trim());
                }
            }
            Err(e) => last_err = format!("{py}: {e}"),
        }
    }
    Err(format!("Local Whisper fallback failed ({last_err}). Save an ElevenLabs key in Settings > APIs or install faster-whisper in ~/.local/whisper-venv."))
}

async fn transcribe(app: &AppState, bot: &Bot, v: &Value) -> Result<Value, String> {
    let (file_name, shown, host_path) = resolve_media_host_path(app, bot, v).await?;
    let script = v["script"].as_str().map(str::trim).filter(|s| !s.is_empty());
    let lang_opt = v["languageCode"].as_str().filter(|l| (2..=3).contains(&l.len()) && l.chars().all(|c| c.is_ascii_alphabetic()));
    let base = file_name.rsplit('/').next().unwrap_or("audio");
    let name = slug(v["name"].as_str().unwrap_or_else(|| base.rsplit_once('.').map_or(base, |(a, _)| a)));

    let mut eleven_err: Option<String> = None;
    if let Some(key) = resolve_elevenlabs_key(&app.cfg.data_dir) {
        let what = if script.is_some() { "Match the script to this audio with ElevenLabs (uses credits)?" } else { "Transcribe this audio with ElevenLabs (uses credits)?" };
        if !app.approve(&bot.id, Action::App, what, Some(&shown)).await {
            return Err("Transcription denied".into());
        }
        let (_, _, bytes) = read_media(app, bot, v).await?;
        let (url, fields, kind) = if let Some(s) = script {
            (format!("{}/v1/forced-alignment", api()), vec![("text", s.to_string())], "align")
        } else {
            let mut f = vec![
                ("model_id", v["modelId"].as_str().filter(|m| !m.is_empty() && m.len() < 64).unwrap_or("scribe_v2").to_string()),
                ("timestamps_granularity", "word".to_string()),
                ("tag_audio_events", "false".to_string()),
                ("diarize", v["diarize"].as_bool().unwrap_or(false).to_string()),
            ];
            if let Some(l) = lang_opt {
                f.push(("language_code", l.to_string()));
            }
            (format!("{}/v1/speech-to-text", api()), f, "stt")
        };
        let (ctype, body) = multipart(&fields, base, &bytes);
        drop(bytes);
        match client()?.post(url).header("xi-api-key", key).header(reqwest::header::CONTENT_TYPE, ctype).body(body).send().await {
            Ok(res) => {
                let status = res.status();
                let raw = res.text().await.unwrap_or_default();
                if status.is_success() {
                    if let Ok(out) = serde_json::from_str::<Value>(&raw) {
                        let words = words_from_api(&out);
                        if !words.is_empty() {
                            let text = script.map(String::from).or_else(|| out["text"].as_str().map(|t| t.trim().to_string())).unwrap_or_default();
                            let language = out["language_code"].as_str().or(lang_opt).unwrap_or("");
                            let saved = save(app, bot, &name, kind, &shown, language, &text, &words, v["videoId"].as_str())?;
                            let note = if kind == "align" {
                                "Script matched to the audio word by word. Captions use the script's spelling."
                            } else {
                                "Speech written out with word times. If the owner wants the script's exact spelling (e.g. Roman Urdu), call again with script for exact alignment."
                            };
                            let mut r = result(&saved, &shown, &words, note);
                            r["engine"] = json!("elevenlabs");
                            if kind == "stt" {
                                r["language"] = json!(language);
                                r["text"] = json!(text.chars().take(1500).collect::<String>());
                            }
                            return Ok(r);
                        }
                    }
                    eleven_err = Some("ElevenLabs returned no words".into());
                } else {
                    eleven_err = Some(api_error(status, &raw));
                }
            }
            Err(e) => eleven_err = Some(format!("ElevenLabs could not be reached: {e}")),
        }
    }

    // Automatic free local Whisper fallback when ElevenLabs key is missing or ElevenLabs fails.
    let (detected_lang, transcribed_text, words) = local_transcribe_whisper(&host_path, lang_opt).await.map_err(|local_e| {
        if let Some(ee) = &eleven_err {
            format!("{ee}. {local_e}")
        } else {
            local_e
        }
    })?;
    let language = if !detected_lang.is_empty() { detected_lang.as_str() } else { lang_opt.unwrap_or("") };
    let text = script.map(String::from).unwrap_or(transcribed_text);
    let saved = save(app, bot, &name, "local_whisper", &shown, language, &text, &words, v["videoId"].as_str())?;
    let note = if eleven_err.is_some() {
        "Transcribed locally with free Whisper fallback after ElevenLabs error. Exact word timings saved in voice_timings."
    } else {
        "Transcribed locally with free Whisper (no ElevenLabs key saved). Exact word timings saved in voice_timings."
    };
    let mut r = result(&saved, &shown, &words, note);
    r["engine"] = json!("local_whisper");
    r["language"] = json!(language);
    r["text"] = json!(text.chars().take(1500).collect::<String>());
    Ok(r)
}

fn timings(app: &AppState, v: &Value) -> Result<Value, String> {
    let c = app.db.conn();
    if ["id", "name", "videoId"].iter().all(|k| v[k].as_str().is_none_or(str::is_empty)) {
        return Ok(list(&c));
    }
    let row = find_row(&c, v)?;
    if let Some(vid) = v["linkVideoId"].as_str().filter(|s| !s.is_empty()) {
        link_video(&c, vid, &row.id, &row.text, row.duration)?;
    }
    let (from, to) = (num(v, "from").unwrap_or(0.0), num(v, "to").unwrap_or(f64::MAX));
    let inside: Vec<&Word> = row.words.iter().filter(|w| w.end >= from && w.start <= to).collect();
    let shown: Vec<String> = inside.iter().take(500).map(|w| format!("{:.2}-{:.2} {}", w.start, w.end, w.text)).collect();
    let sentences = cues(&row.words, CueOpts::SENTENCES);
    let mut out = json!({
        "id": row.id, "name": row.name, "kind": row.kind, "audio": row.audio, "language": row.language,
        "durationSec": row.duration, "videoId": row.video_id,
        "text": row.text.chars().take(4000).collect::<String>(),
        "sentences": cue_json(&sentences.into_iter().filter(|s| s.end >= from && s.start <= to).take(200).collect::<Vec<_>>()),
        "words": shown,
    });
    if inside.len() > 500 {
        out["note"] = json!(format!("{} words in range; first 500 shown. Use from and to (seconds) for the rest.", inside.len()));
    }
    if let Some(q) = v["find"].as_str().filter(|q| !q.trim().is_empty()) {
        out["found"] = json!(find(&row.words, q));
    }
    Ok(out)
}

fn captions(app: &AppState, bot: &Bot, v: &Value) -> Result<Value, String> {
    let row = find_row(&app.db.conn(), v)?;
    let mut words = row.words.clone();
    if num(v, "from").is_some() || num(v, "to").is_some() {
        words = window(&words, num(v, "from").unwrap_or(0.0), num(v, "to").unwrap_or(f64::MAX));
    }
    let max_words = v["maxWords"].as_u64().map(|n| n.clamp(1, 12) as usize).unwrap_or(CueOpts::CAPTIONS.max_words);
    let max_chars = v["maxChars"].as_u64().map(|n| n.clamp(8, 80) as usize).unwrap_or(CueOpts::CAPTIONS.max_chars);
    let o = CueOpts { max_words, max_chars, ..CueOpts::CAPTIONS };
    let list = cues(&words, o);
    let offset = v["offsetSec"].as_f64().filter(|x| x.is_finite()).unwrap_or(0.0);
    let line = if max_words == 1 { max_chars } else { max_chars.div_ceil(2).max(8) };
    let file = slug(v["file"].as_str().unwrap_or("captions-custom"));
    let rel = format!("voice/{}/{file}.srt", row.name);
    crate::broker_files::replace_scratch(app, &bot.id, &rel, srt(&list, offset, line).as_bytes())?;
    Ok(json!({
        "srt": format!("/outputs/{rel}"),
        "cues": list.len(),
        "first": cue_json(&list.iter().take(8).map(|c| Cue { start: r3(c.start + offset), end: r3(c.end + offset), text: c.text.clone() }).collect::<Vec<_>>()),
        "note": "Burn with ffmpeg: -vf \"subtitles=<file>:force_style='FontSize=12,Outline=2,MarginV=60'\". Times already include offsetSec.",
    }))
}

pub fn tools() -> Vec<Value> {
    let file_props = json!({
        "path": { "type": "string", "description": "A workspace file, e.g. the audio or video the owner sent (.zev-files/<bot>/sent/...)." },
        "source": { "type": "string", "description": "A file in your /outputs, e.g. reels/<slug>/voice.mp3 or recordings/<name>.mp4." }
    });
    let mut transcribe_props = file_props.clone();
    for (k, val) in [
        ("script", json!({ "type": "string", "description": "The exact words spoken, when known (your script or the owner's). Gives exact alignment in the script's spelling, e.g. Roman Urdu." })),
        ("languageCode", json!({ "type": "string", "description": "Optional ISO code (ur, hi, en). Leave out for mixed or unknown speech: it is detected." })),
        ("diarize", json!({ "type": "boolean", "description": "Tell speakers apart (speaker on each word)." })),
        ("name", json!({ "type": "string", "description": "Short name for the files (voice/<name>/)." })),
        ("videoId", json!({ "type": "string", "description": "Content Studio video to link: its transcript and timings are set." })),
        ("modelId", json!({ "type": "string", "description": "Speech-to-text model, default scribe_v2." })),
    ] {
        transcribe_props[k] = val;
    }
    vec![
        json!({"type":"function","function":{
            "name": "voice_generate",
            "description": "Make a voiceover with ElevenLabs (owner's key in Settings > APIs) and get the time of every word with it. Saves /outputs/voice/<name>/voice.mp3, timings.json (every word with start and end seconds), captions.srt (2-line captions) and words.srt (one word at a time). Use this for every voiceover instead of plain text-to-speech, so captions, cuts and shots line up with the voice.",
            "parameters": {"type":"object","properties":{
                "text": {"type":"string","description":"The words to speak, as they should appear in captions (Roman Urdu, Urdu, Hindi or English)."},
                "voiceId": {"type":"string","description":"ElevenLabs voice id (the one the owner chose)."},
                "name": {"type":"string","description":"Short name, e.g. the reel slug."},
                "modelId": {"type":"string","description":"Default eleven_multilingual_v2; eleven_v3 also works."},
                "languageCode": {"type":"string","description":"Optional ISO code; ignored by multilingual_v2."},
                "voiceSettings": {"type":"object","description":"Optional ElevenLabs voice_settings (stability, similarity_boost, style, speed)."},
                "videoId": {"type":"string","description":"Optional Content Studio video to link."}
            },"required":["text","voiceId"],"additionalProperties":false}
        }}),
        json!({"type":"function","function":{
            "name": "voice_transcribe",
            "description": "Find when every word is spoken in an audio or video file the owner gave, a voice made elsewhere (e.g. Composio ElevenLabs) or a screen recording: ElevenLabs speech-to-text with word times (Urdu, Hindi, English and mixed). Give script when the words are known: they are then matched to the audio exactly. Saves timings.json, captions.srt and words.srt in /outputs/voice/<name>/. Files over 200 MB: extract the audio with ffmpeg first.",
            "parameters": {"type":"object","properties": transcribe_props, "additionalProperties": false}
        }}),
        json!({"type":"function","function":{
            "name": "voice_timings",
            "description": "Read saved word timings: which word is spoken when, sentences with start and end (for cuts and shot changes), and find to get when a word or phrase is said. No arguments: list recent timings. linkVideoId links a timing to a Content Studio video.",
            "parameters": {"type":"object","properties":{
                "id": {"type":"string"}, "name": {"type":"string"}, "videoId": {"type":"string"},
                "from": {"type":"number","description":"Seconds; only words from here."},
                "to": {"type":"number","description":"Seconds; only words up to here."},
                "find": {"type":"string","description":"A word or phrase to locate."},
                "linkVideoId": {"type":"string"}
            },"additionalProperties":false}
        }}),
        json!({"type":"function","function":{
            "name": "voice_captions",
            "description": "Write an SRT from saved word timings with exact times. from/to cut out one part (its times start at 0, for a reel cut from a long video); offsetSec moves every caption, e.g. 2.0 when the voice starts 2 s into the video. maxWords 1 gives one word at a time.",
            "parameters": {"type":"object","properties":{
                "id": {"type":"string"}, "name": {"type":"string"}, "videoId": {"type":"string"},
                "from": {"type":"number"}, "to": {"type":"number"},
                "offsetSec": {"type":"number"},
                "maxWords": {"type":"integer","minimum":1,"maximum":12},
                "maxChars": {"type":"integer","minimum":8,"maximum":80},
                "file": {"type":"string","description":"File name without .srt."}
            },"additionalProperties":false}
        }}),
    ]
}

pub fn handles(name: &str) -> bool {
    matches!(name, "voice_generate" | "voice_transcribe" | "voice_timings" | "voice_captions")
}

pub async fn run(app: &AppState, bot: &Bot, name: &str, v: &Value) -> Result<Value, String> {
    let out = match name {
        "voice_generate" => generate(app, bot, v).await,
        "voice_transcribe" => transcribe(app, bot, v).await,
        "voice_timings" => timings(app, v),
        "voice_captions" => captions(app, bot, v),
        _ => Err(format!("Unknown voice tool {name}")),
    }?;
    if name != "voice_timings" || v["linkVideoId"].is_string() {
        app.send(json!({ "type": "workspace", "area": "content" }));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(t: &str, s: f64, e: f64) -> Word {
        Word { text: t.into(), start: s, end: e, speaker: None }
    }

    #[test]
    fn tts_alignment_becomes_words() {
        let out = json!({
            "audio_base64": "",
            "alignment": {
                "characters": ["A","p","n","i"," ","d","u","k","a","a","n"," ","o","n","l","i","n","e","!"],
                "character_start_times_seconds": [0.0,0.05,0.1,0.15,0.2,0.25,0.3,0.35,0.4,0.45,0.5,0.55,0.9,0.95,1.0,1.05,1.1,1.15,1.2],
                "character_end_times_seconds":   [0.05,0.1,0.15,0.2,0.25,0.3,0.35,0.4,0.45,0.5,0.55,0.9,0.95,1.0,1.05,1.1,1.15,1.2,1.3]
            }
        });
        let words = tts_words(&out);
        assert_eq!(words, vec![w("Apni", 0.0, 0.2), w("dukaan", 0.25, 0.55), w("online!", 0.9, 1.3)]);
    }

    #[test]
    fn tts_falls_back_to_normalized_alignment() {
        let out = json!({"alignment": null, "normalized_alignment": {
            "characters": ["H","i"], "character_start_times_seconds": [0.1, 0.2], "character_end_times_seconds": [0.2, 0.3]}});
        assert_eq!(tts_words(&out), vec![w("Hi", 0.1, 0.3)]);
    }

    #[test]
    fn stt_words_skip_spacing_and_events() {
        let out = json!({"language_code":"ur","text":"آپ کی دکان","words":[
            {"text":"آپ","start":0.1,"end":0.3,"type":"word","speaker_id":"speaker_0"},
            {"text":" ","start":0.3,"end":0.35,"type":"spacing"},
            {"text":"(laughter)","start":0.35,"end":0.9,"type":"audio_event"},
            {"text":"کی","start":0.9,"end":1.0,"type":"word"},
            {"text":"دکان","start":1.0,"end":1.4,"type":"word"}
        ]});
        let words = words_from_api(&out);
        assert_eq!(words.len(), 3);
        assert_eq!(words[0].speaker.as_deref(), Some("speaker_0"));
        assert_eq!(words[2].text, "دکان");
    }

    #[test]
    fn forced_alignment_words_have_no_type() {
        let out = json!({"words":[{"text":"Acme","start":0.2,"end":0.6,"loss":0.1},{"text":"","start":0.6,"end":0.7}],"loss":0.1});
        assert_eq!(words_from_api(&out), vec![w("Acme", 0.2, 0.6)]);
    }

    #[test]
    fn captions_break_at_sentences_pauses_and_limits() {
        let words = vec![
            w("Ab", 0.0, 0.2), w("dukaan", 0.25, 0.6), w("online.", 0.65, 1.0),
            w("Sirf", 1.1, 1.3), w("5", 1.35, 1.5), w("minute", 1.55, 1.9),
            w("mein", 3.0, 3.2),
        ];
        let c = cues(&words, CueOpts::CAPTIONS);
        let texts: Vec<&str> = c.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, vec!["Ab dukaan online.", "Sirf 5 minute", "mein"]);
        assert_eq!((c[0].start, c[0].end), (0.0, 1.0));
        let one = cues(&words, CueOpts::WORDS);
        assert_eq!(one.len(), words.len());
    }

    #[test]
    fn srt_is_offset_and_wrapped() {
        let c = vec![Cue { start: 0.5, end: 1.75, text: "Apni dukaan online karein aaj hi".into() }];
        let s = srt(&c, 2.0, 18);
        assert_eq!(s, "1\n00:00:02,500 --> 00:00:03,750\nApni dukaan online\nkarein aaj hi\n\n");
        assert_eq!(srt_time(3725.004), "01:02:05,004");
    }

    #[test]
    fn find_and_window_and_snap() {
        let words = vec![w("Acme", 0.0, 0.5), w("pe", 0.6, 0.7), w("store", 0.8, 1.2), w("banao.", 1.3, 1.8)];
        let hits = find(&words, "store banao");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["start"], 0.8);
        assert_eq!(hits[0]["end"], 1.8);
        assert_eq!(find(&words, "ACME").len(), 1);
        let cut = window(&words, 0.6, 1.8);
        assert_eq!(cut.first().map(|w| w.start), Some(0.0));
        assert_eq!(cut.len(), 3);
        assert_eq!(snap_cut(&words, Some(0.3), Some(1.5)), (Some(0.0), Some(1.8)));
        assert_eq!(snap_cut(&words, Some(0.55), None), (Some(0.55), None));
    }

    #[test]
    fn multipart_body_has_fields_and_file() {
        let (ct, body) = multipart(&[("model_id", "scribe_v2".into())], "voice.mp3", b"ID3data");
        let b = String::from_utf8_lossy(&body);
        let boundary = ct.split("boundary=").nth(1).unwrap();
        assert!(b.contains("name=\"model_id\"\r\n\r\nscribe_v2\r\n"));
        assert!(b.contains("filename=\"voice.mp3\"\r\nContent-Type: audio/mpeg\r\n\r\nID3data"));
        assert!(b.ends_with(&format!("--{boundary}--\r\n")));
    }

    /// A stand-in for ElevenLabs: answers each request by its path and returns what it received.
    async fn mock_elevenlabs() -> (String, tokio::sync::mpsc::UnboundedReceiver<(String, Vec<u8>)>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else { return };
                let mut buf = Vec::new();
                let mut tmp = [0u8; 65536];
                let (head, len) = loop {
                    let n = s.read(&mut tmp).await.unwrap();
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..i]).to_string();
                        let len = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())).unwrap_or(0);
                        buf.drain(..i + 4);
                        break (head, len);
                    }
                };
                while buf.len() < len {
                    let n = s.read(&mut tmp).await.unwrap();
                    buf.extend_from_slice(&tmp[..n]);
                }
                let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                let body = if path.contains("with-timestamps") {
                    json!({"audio_base64": base64::engine::general_purpose::STANDARD.encode(b"ID3fake-mp3"),
                        "alignment": {"characters": ["H","i"," ","R","o","b","e","r","t"],
                            "character_start_times_seconds": [0.0,0.1,0.2,0.3,0.35,0.4,0.45,0.5,0.55],
                            "character_end_times_seconds": [0.1,0.2,0.3,0.35,0.4,0.45,0.5,0.55,0.7]}})
                } else if path.contains("forced-alignment") {
                    json!({"words": [{"text":"Acme","start":0.1,"end":0.5,"loss":0.2},{"text":"zindabad.","start":0.6,"end":1.2,"loss":0.2}], "loss": 0.2})
                } else {
                    json!({"language_code":"urd","text":"Acme zindabad","words":[
                        {"text":"Acme","start":0.1,"end":0.5,"type":"word"},{"text":" ","start":0.5,"end":0.6,"type":"spacing"},
                        {"text":"zindabad","start":0.6,"end":1.2,"type":"word"}]})
                }
                .to_string();
                let _ = tx.send((head, buf.clone()));
                let reply = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let _ = s.write_all(reply.as_bytes()).await;
            }
        });
        (format!("http://{addr}"), rx)
    }

    #[tokio::test]
    async fn generates_and_transcribes_through_elevenlabs() {
        use crate::{db::Db, runner::{App, Config}};
        let dir = std::env::temp_dir().join(format!("zev-voice-{}", crate::short_id()));
        let db = Db::open(std::path::Path::new(":memory:")).unwrap();
        let bot = db.create_bot("Video Editor", "#abcdef", "waddle", "pi", None, false);
        let app = App::new(db, Config {
            data_dir: dir.join("private"), workspace: dir.join("work"), user_name: "Owner".into(),
            bin_dir: dir.join("bin"), api_url: "http://localhost".into(), bot_token: "t".into(),
            run_timeout: Duration::from_secs(60), default_harness: "pi".into(),
        }, None);
        std::fs::create_dir_all(&app.cfg.data_dir).unwrap();
        std::fs::create_dir_all(app.cfg.workspace.join(".zev-files/x/sent")).unwrap();
        app.activate_for_test(&bot.id);
        app.db.set_permission("app_approval_policy", "allow").unwrap();

        // No key yet: a clear message, nothing sent.
        let err = run(&app, &bot, "voice_generate", &json!({"text":"Hi","voiceId":"abc123"})).await.unwrap_err();
        assert!(err.contains("Settings > APIs"));

        let s = crate::integrations::StoredIntegrations { elevenlabs_api_key: "test-key".into(), ..Default::default() };
        crate::integrations::save_stored(&app.cfg.data_dir, &s).unwrap();
        let (base, mut seen) = mock_elevenlabs().await;
        *API_OVERRIDE.lock().unwrap() = Some(base);

        let out = run(&app, &bot, "voice_generate", &json!({"text":"Hi Robert","voiceId":"abc123","name":"Reel One"})).await.unwrap();
        let (head, _) = seen.recv().await.unwrap();
        assert!(head.contains("/v1/text-to-speech/abc123/with-timestamps"));
        assert!(head.to_ascii_lowercase().contains("xi-api-key: test-key"));
        assert_eq!(out["audio"], "/outputs/voice/reel-one/voice.mp3");
        let scratch = app.cfg.data_dir.join("outputs").join(&bot.id).join("voice/reel-one");
        assert_eq!(std::fs::read(scratch.join("voice.mp3")).unwrap(), b"ID3fake-mp3");
        let srt = std::fs::read_to_string(scratch.join("words.srt")).unwrap();
        assert!(srt.contains("00:00:00,300 --> 00:00:00,700\nRobert"), "{srt}");

        // The owner's own audio: speech-to-text, then with the script: forced alignment.
        std::fs::write(app.cfg.workspace.join(".zev-files/x/sent/my voice.mp3"), vec![7u8; 4000]).unwrap();
        let stt = run(&app, &bot, "voice_transcribe", &json!({"path":".zev-files/x/sent/my voice.mp3"})).await.unwrap();
        let (head, body) = seen.recv().await.unwrap();
        assert!(head.contains("/v1/speech-to-text"));
        let b = String::from_utf8_lossy(&body);
        assert!(b.contains("name=\"model_id\"\r\n\r\nscribe_v2") && b.contains("timestamps_granularity\"\r\n\r\nword"));
        assert_eq!(stt["summary"]["words"], 2);
        assert_eq!(stt["language"], "urd");

        let video = crate::studio::create_video(&app.db.conn(), &json!({"brand":"Acme","title":"Promo"})).unwrap();
        let vid = video["id"].as_str().unwrap();
        let al = run(&app, &bot, "voice_transcribe", &json!({"path":".zev-files/x/sent/my voice.mp3","script":"Acme zindabad.","videoId":vid})).await.unwrap();
        let (head, body) = seen.recv().await.unwrap();
        assert!(head.contains("/v1/forced-alignment"));
        assert!(String::from_utf8_lossy(&body).contains("name=\"text\"\r\n\r\nAcme zindabad."));
        assert!(al["id"].as_str().unwrap().starts_with("vt_"));
        assert_eq!(crate::voice::video_words(&app.db.conn(), vid).map(|w| w.len()), Some(2));

        let t = run(&app, &bot, "voice_timings", &json!({"videoId": vid, "find": "zindabad"})).await.unwrap();
        assert_eq!(t["found"][0]["start"], 0.6);
        assert_eq!(t["sentences"][0]["text"], "Acme zindabad.");
        let list = run(&app, &bot, "voice_timings", &json!({})).await.unwrap();
        assert_eq!(list["timings"].as_array().unwrap().len(), 3);
        let c = run(&app, &bot, "voice_captions", &json!({"videoId": vid, "offsetSec": 2.0, "maxWords": 1})).await.unwrap();
        assert_eq!(c["cues"], 2);
        assert_eq!(c["first"][0]["start"], 2.1);
        *API_OVERRIDE.lock().unwrap() = None;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn saves_and_links_timings_in_db() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE preferences (key TEXT PRIMARY KEY, value TEXT NOT NULL);").unwrap();
        crate::planner::init(&c).unwrap();
        crate::queue::init(&c).unwrap();
        crate::studio::init(&c).unwrap();
        init(&c).unwrap();
        let video = crate::studio::create_video(&c, &json!({"brand":"Acme","title":"Walkthrough"})).unwrap();
        let vid = video["id"].as_str().unwrap();
        let words = vec![w("Hello", 0.0, 0.4)];
        c.execute(
            "INSERT INTO voice_timings (id, name, kind, words_json, created_at) VALUES ('vt_1','x','stt',?1,1)",
            [serde_json::to_string(&words).unwrap()],
        )
        .unwrap();
        link_video(&c, vid, "vt_1", "Hello", Some(0.4)).unwrap();
        assert_eq!(video_words(&c, vid), Some(words));
        assert!(link_video(&c, "missing", "vt_1", "", None).is_err());
        assert_eq!(slug("Reel 1: Fast Launch!"), "reel-1-fast-launch");
    }

    #[test]
    fn parses_local_whisper_word_json() {
        let raw = r#"{"text":"Launch your business today.","language":"en","words":[{"word":"Launch","start":0.05,"end":0.42},{"word":"your","start":0.44,"end":0.62},{"word":"business","start":0.65,"end":1.10},{"word":"today.","start":1.12,"end":1.55}]}"#;
        let (lang, text, words) = parse_local_whisper_json(raw).unwrap();
        assert_eq!(text, "Launch your business today.");
        assert_eq!(lang, "en");
        assert_eq!(words.len(), 4);
        assert_eq!(words[0].text, "Launch");
        assert!((words[3].end - 1.55).abs() < 0.001);
    }
}
