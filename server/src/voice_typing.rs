//! Fast voice typing endpoint: transcribes spoken Urdu/English audio and cleans it into
//! natural Roman Urdu or English using DeepSeek v4.1 Flash 1214 (or a fast fallback model).

use crate::ai::{self, Connection};
use crate::{AppState, Res, bad, integrations, owner_request, voice};
use axum::{
    Json,
    body::Bytes,
    extract::State,
    http::{HeaderMap, header},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::Mutex;

pub const VOICE_TYPING_MAX_BYTES: usize = 25 * 1024 * 1024;
const MIN_AUDIO_BYTES: usize = 400;
/// A long recording takes a while to upload and transcribe; the phone waits longer than this.
const LONG_AUDIO_WAIT: Duration = Duration::from_secs(90);
/// Long dictation is cleaned in pieces of about this many words, side by side.
const CLEAN_WORDS: usize = 60;
const CLEAN_AT_ONCE: usize = 6;
/// A piece that takes longer than this keeps the words as they were heard.
const CLEAN_PIECE_WAIT: Duration = Duration::from_secs(12);

pub const VOICE_TYPING_SYSTEM_PROMPT: &str = r#"You clean raw voice-typing transcripts into the exact prompt the user wants to send to an AI assistant.
Rules:
1. Output ONLY the cleaned prompt text. No quotes, no explanations, no prefixes, no markdown fences.
2. STRICTLY NEVER TRANSLATE: NEVER translate Urdu or Hindi into English. If the speaker speaks Urdu or Hindi (whether the raw transcript is in Urdu script, Devanagari Hindi script, or Roman Urdu), ALWAYS transliterate every Urdu/Hindi word phonetically into natural Pakistani Roman Urdu (Latin alphabet). Keep only words the speaker actually spoke in English in English.
3. Pure English: Only if the entire raw transcript is pure English, write in clean English. Any other language: write it in that language and its usual script, never translated.
4. NON-NEGOTIABLE WORD PRESERVATION: Preserve EVERY spoken word and clause from the VERY FIRST word to the VERY LAST word. NEVER drop words from the start, middle, or end. NEVER summarize, shorten, trim, or omit any part of what the speaker said. Do NOT rewrite, summarize, expand, or change what they asked.
5. Minimal Safe Cleanup: Fix spelling mistakes and misheard technical or brand names (e.g. ZevBot, Claude, DeepSeek, APK, Android, API, GitHub, VPS, React, Flutter). Remove ONLY pure meaningless filler noises (uh, um, aa, uu, hmm) or exact immediate word stutters (e.g. "karo karo" -> "karo"). Never delete real words or clauses. Add light natural punctuation.
6. MISHEARD WORDS: Speakers often mix their own language with English tech words, for example Urdu with a Punjabi-flavoured pronunciation. When a word makes no sense where it stands, but a word that SOUNDS nearly the same does, write the word that fits (e.g. "sir vary ko" -> "server ko", "dip loye" -> "deploy", "kamaat" -> "comment"). If you are not sure, keep the word as it was heard. Never swap a word that already makes sense.
7. SAME SPELLING EVERY TIME: for Urdu and Hindi, use the common Pakistani spellings: main, mein (= in), hai, hain, hun, nahi, kya, kyun, kaise, kahan, yeh, woh, mujhe, tumhe, isko, usko, karo, karna, kar do, raha, rahi, wala, wali, bhi, abhi, phir, theek, acha, bohot, sab, sath, liye, taake, lekin, agar, jab, tak. English words keep English spelling (video, browser, button, schedule, editor).

Examples:
Input: ہیلو، کیا حال ہے آپ کے، ٹھیک ہیں آپ؟
Output: Hello, kya haal hai aapke, theek hain aap?

Input: हेलो, क्या हाल है आपके, ठीक हैं आप?
Output: Hello, kya haal hai aapke, theek hain aap?

Input: यार आ उ मतलब ये android app पे एक feature add करो, एक feature add करो
Output: Yaar yeh Android app pe ek feature add karo

Input: Please check the server logs and fix the bug
Output: Please check the server logs and fix the bug"#;

const STRICT_PRESERVE_ADDENDUM: &str = "\n\nCRITICAL RETRY INSTRUCTION: Your previous output dropped spoken words. Output EVERY SINGLE spoken word from the very first word to the very last word with ZERO omissions, ZERO trimming, and ZERO summarization.";

fn http_client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(8))
                .timeout(Duration::from_secs(25))
                .pool_idle_timeout(Duration::from_secs(90))
                .build()
                .map_err(|_| "Cannot create voice-typing HTTP client".to_string())
        })
        .as_ref()
        .map_err(|e| e.clone())
}

pub fn extension_for_content_type(ct: &str) -> &'static str {
    let base = ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match base.as_str() {
        "audio/webm" | "video/webm" => "webm",
        "audio/mp4" | "audio/m4a" | "audio/x-m4a" | "audio/aac" => "m4a",
        "audio/ogg" | "audio/opus" => "ogg",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/flac" => "flac",
        _ => "m4a",
    }
}

pub fn mime_for_extension(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "webm" => "audio/webm",
        "m4a" | "mp4" | "aac" => "audio/mp4",
        "ogg" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        _ => "audio/mp4",
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Extracts the audio part from a multipart/form-data payload without requiring axum's multipart feature.
pub fn parse_multipart_audio(content_type: &str, body: &[u8]) -> Result<(String, String, Vec<u8>), String> {
    let boundary = content_type
        .split(';')
        .skip(1)
        .find_map(|part| {
            let trimmed = part.trim();
            let (k, v) = trimmed.split_once('=')?;
            if k.trim().eq_ignore_ascii_case("boundary") {
                Some(v.trim().trim_matches('"').to_string())
            } else {
                None
            }
        })
        .filter(|b| !b.is_empty())
        .ok_or_else(|| "Missing multipart boundary".to_string())?;

    let delim = format!("--{boundary}").into_bytes();
    let mut pos = find_bytes(body, &delim).ok_or_else(|| "Invalid multipart body".to_string())?;
    let mut fallback: Option<(String, String, Vec<u8>)> = None;

    while pos < body.len() {
        pos += delim.len();
        if body[pos..].starts_with(b"--") {
            break;
        }
        if body[pos..].starts_with(b"\r\n") {
            pos += 2;
        } else if body[pos..].starts_with(b"\n") {
            pos += 1;
        }
        let next = find_bytes(&body[pos..], &delim).map(|i| pos + i).unwrap_or(body.len());
        let part = &body[pos..next];
        pos = next;

        let (head_end, sep_len) = if let Some(i) = find_bytes(part, b"\r\n\r\n") {
            (i, 4)
        } else if let Some(i) = find_bytes(part, b"\n\n") {
            (i, 2)
        } else {
            continue;
        };
        let headers_str = String::from_utf8_lossy(&part[..head_end]);
        let mut data = &part[head_end + sep_len..];
        if data.ends_with(b"\r\n") {
            data = &data[..data.len() - 2];
        } else if data.ends_with(b"\n") {
            data = &data[..data.len() - 1];
        }

        let mut field_name = String::new();
        let mut filename = String::new();
        let mut part_ct = String::from("application/octet-stream");
        for line in headers_str.lines() {
            if let Some((k, v)) = line.split_once(':') {
                let kl = k.trim().to_ascii_lowercase();
                if kl == "content-disposition" {
                    for seg in v.split(';').skip(1) {
                        if let Some((pk, pv)) = seg.trim().split_once('=') {
                            let val = pv.trim().trim_matches('"').to_string();
                            if pk.trim().eq_ignore_ascii_case("name") {
                                field_name = val;
                            } else if pk.trim().eq_ignore_ascii_case("filename") {
                                filename = val;
                            }
                        }
                    }
                } else if kl == "content-type" {
                    part_ct = v.trim().to_string();
                }
            }
        }

        if data.is_empty() {
            continue;
        }
        let chosen_name = if !filename.is_empty() {
            filename.clone()
        } else {
            format!("voice.{}", extension_for_content_type(&part_ct))
        };
        if field_name.eq_ignore_ascii_case("audio") || field_name.eq_ignore_ascii_case("file") {
            return Ok((chosen_name, part_ct, data.to_vec()));
        }
        if !filename.is_empty() && fallback.is_none() {
            fallback = Some((chosen_name, part_ct, data.to_vec()));
        }
    }

    fallback.ok_or_else(|| "No audio file found in upload".to_string())
}

pub fn normalize_cleaned_text(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    // Strip any accidental <think>...</think> reasoning block.
    while let (Some(start), Some(end)) = (s.find("<think>"), s.find("</think>")) {
        if end > start {
            s = format!("{}{}", &s[..start], &s[end + "</think>".len()..]).trim().to_string();
        } else {
            break;
        }
    }
    // Strip wrapping markdown fences if a model accidentally added them.
    if s.starts_with("```") && s.ends_with("```") && s.len() > 6 {
        if let Some(nl) = s.find('\n') {
            s = s[nl + 1..s.len() - 3].trim().to_string();
        }
    }
    // Strip matching outer quotes.
    for q in ['"', '\''] {
        if s.len() >= 2 && s.starts_with(q) && s.ends_with(q) {
            let inner = s[1..s.len() - 1].trim();
            if !inner.contains(q) {
                s = inner.to_string();
            }
        }
    }
    s.trim().to_string()
}

pub struct CleanupTarget {
    pub connection: Connection,
    pub api_model: String,
    pub route_id: String,
}

/// Picks the best configured model for fast voice-typing cleanup:
/// 1) DeepSeek v4.1 Flash 1214 (exact user requirement)
/// 2) Any DeepSeek Flash model
/// 3) Any fast OpenAI-compatible model (flash / mini / haiku / nano)
/// 4) First configured OpenAI-compatible model
pub fn pick_cleanup_target(
    connections: &[Connection],
    extra: &std::collections::BTreeMap<String, Vec<String>>,
) -> Option<CleanupTarget> {
    let mut candidates: Vec<(u8, &Connection, String)> = Vec::new();
    for conn in connections {
        if conn.kind != "openai" || conn.base_url.trim().is_empty() || conn.key.trim().is_empty() {
            continue;
        }
        let mut ids = conn.models.clone();
        if let Some(more) = extra.get(&conn.id) {
            for m in more {
                if !ids.contains(m) {
                    ids.push(m.clone());
                }
            }
        }
        for model_id in ids {
            let lower = model_id.to_ascii_lowercase();
            let rank = if lower.contains("deepseek-v4.1-flash-1214") {
                0
            } else if lower.contains("deepseek") && lower.contains("flash") {
                1
            } else if lower.contains("flash") || lower.contains("mini") || lower.contains("nano") || lower.contains("haiku") {
                2
            } else {
                3
            };
            candidates.push((rank, conn, model_id));
        }
    }
    candidates.sort_by_key(|(rank, _, _)| *rank);
    candidates.into_iter().next().map(|(_, conn, api_model)| CleanupTarget {
        route_id: format!("{}/{api_model}", conn.id),
        connection: conn.clone(),
        api_model,
    })
}

const GEMINI_OPENAI_BASE: &str = "https://generativelanguage.googleapis.com/v1beta/openai";
const GEMINI_CLEANUP_MODEL: &str = "gemini-3.5-flash-lite";

/// The model that cleans dictation: a connected API model, else Gemini with the key from
/// Settings, so that a Gemini key alone is enough for Roman Urdu.
pub fn resolve_cleanup_target(data: &Path) -> Option<CleanupTarget> {
    let connections = ai::providers(data).unwrap_or_default();
    pick_cleanup_target(&connections, &ai::extra_models(data))
        .or_else(|| integrations::gemini_api_key(data).map(|key| gemini_cleanup_target(&key)))
}

fn gemini_cleanup_target(key: &str) -> CleanupTarget {
    CleanupTarget {
        connection: Connection {
            id: "gemini".into(),
            name: "Gemini".into(),
            kind: "openai".into(),
            base_url: GEMINI_OPENAI_BASE.into(),
            key: key.trim().into(),
            models: vec![GEMINI_CLEANUP_MODEL.into()],
        },
        api_model: GEMINI_CLEANUP_MODEL.into(),
        route_id: format!("gemini/{GEMINI_CLEANUP_MODEL}"),
    }
}

/// The effort to ask for first. DeepSeek thinks long unless told otherwise; Gemini's small model
/// needs no such setting, and leaving it out saves a refused request.
fn cleanup_effort(target: &CleanupTarget) -> Option<&'static str> {
    (!target.connection.base_url.contains("generativelanguage.googleapis.com")).then_some("low")
}

async fn transcribe_elevenlabs(key: &str, filename: &str, bytes: &[u8]) -> Result<String, String> {
    let fields = vec![
        ("model_id", "scribe_v2".to_string()),
        ("timestamps_granularity", "none".to_string()),
        ("tag_audio_events", "false".to_string()),
        ("diarize", "false".to_string()),
    ];
    let (ctype, body) = voice::multipart(&fields, filename, bytes);
    let client = http_client()?;
    let res = client
        .post("https://api.elevenlabs.io/v1/speech-to-text")
        .header("xi-api-key", key)
        .timeout(LONG_AUDIO_WAIT)
        .header(reqwest::header::CONTENT_TYPE, ctype)
        .body(body)
        .send()
        .await
        .map_err(|e| format!("ElevenLabs STT unreachable: {e}"))?;
    let status = res.status();
    let raw = res.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(voice::api_error(status, &raw));
    }
    let v: Value = serde_json::from_str(&raw).map_err(|_| "Invalid ElevenLabs STT response".to_string())?;
    Ok(v["text"].as_str().unwrap_or("").trim().to_string())
}

async fn transcribe_openai_whisper(
    conn: &Connection,
    filename: &str,
    bytes: &[u8],
) -> Result<String, String> {
    let lower_url = conn.base_url.to_ascii_lowercase();
    let model = if lower_url.contains("groq.com") {
        "whisper-large-v3-turbo"
    } else {
        "whisper-1"
    };
    let fields = vec![
        ("model", model.to_string()),
        ("response_format", "json".to_string()),
    ];
    let (ctype, body) = voice::multipart(&fields, filename, bytes);
    let client = http_client()?;
    let url = format!("{}/audio/transcriptions", conn.base_url.trim_end_matches('/'));
    let res = client
        .post(url)
        .bearer_auth(&conn.key)
        .timeout(LONG_AUDIO_WAIT)
        .header(reqwest::header::CONTENT_TYPE, ctype)
        .body(body)
        .send()
        .await
        .map_err(|e| format!("Whisper STT unreachable: {e}"))?;
    let status = res.status();
    let raw = res.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "Whisper STT HTTP {}: {}",
            status.as_u16(),
            raw.chars().take(200).collect::<String>()
        ));
    }
    let v: Value = serde_json::from_str(&raw).map_err(|_| "Invalid Whisper STT response".to_string())?;
    Ok(v["text"].as_str().unwrap_or("").trim().to_string())
}

/// Google's speech model for recordings first, then a general one if the account can't use it.
const GEMINI_AUDIO_MODELS: [&str; 2] = ["gemini-transcribe-1", "gemini-3.5-flash-lite"];

/// The request for one recording. The speech model takes no prompt, only its own settings.
fn gemini_audio_request(model: &str, mime: &str, audio_b64: &str) -> Value {
    let audio = json!({ "inline_data": { "mime_type": mime, "data": audio_b64 } });
    if model.contains("transcribe") {
        return json!({
            "contents": [{ "parts": [audio] }],
            "generationConfig": {
                "audioTranscriptionConfig": {
                    "languageCodes": [],
                    "customVocabulary": crate::voice_live::known_names()
                }
            }
        });
    }
    let prompt = "Transcribe this audio verbatim in the exact language spoken. If spoken in Urdu or Hindi, write in natural Pakistani Roman Urdu (Latin alphabet) — NEVER translate Urdu or Hindi into English. Keep only English words the speaker actually spoke in English. Output ONLY the transcript.";
    json!({
        "contents": [{ "parts": [{ "text": prompt }, audio] }],
        "generationConfig": { "temperature": 0.0, "maxOutputTokens": 8192 }
    })
}

async fn transcribe_gemini_audio(key: &str, filename: &str, bytes: &[u8]) -> Result<String, String> {
    let ext = filename.rsplit('.').next().unwrap_or("m4a");
    let mime = mime_for_extension(ext);
    let audio_b64 = B64.encode(bytes);
    let client = http_client()?;
    let mut last_err = String::new();
    for model in GEMINI_AUDIO_MODELS {
        let url = format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent");
        let res = match client
            .post(&url)
            .header("x-goog-api-key", key)
            .timeout(LONG_AUDIO_WAIT)
            .json(&gemini_audio_request(model, mime, &audio_b64))
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                last_err = format!("Gemini {model} unreachable: {}", e.without_url());
                continue;
            }
        };
        let status = res.status();
        let raw = res.text().await.unwrap_or_default();
        if !status.is_success() {
            last_err = format!("Gemini {model} HTTP {}", status.as_u16());
            continue;
        }
        let v: Value = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(_) => {
                last_err = format!("Gemini {model} invalid JSON");
                continue;
            }
        };
        let text = v["candidates"][0]["content"]["parts"]
            .as_array()
            .map(|parts| {
                parts
                    .iter()
                    .filter_map(|p| p["text"].as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let trimmed = normalize_cleaned_text(&text);
        if !trimmed.is_empty() {
            return Ok(trimmed);
        }
        last_err = format!("Gemini {model} empty transcript");
    }
    Err(last_err)
}

/// Persistent warm faster-whisper worker: keeps the int8 model loaded in RAM (0ms load after
/// first call), uses greedy beam_size=1 + no word timestamps for ~3-5x speedup, and forces
/// language="ur" whenever Whisper base misdetects Urdu as Hindi ("hi") so it NEVER outputs
/// broken English translations.
const WARM_WHISPER_WORKER_SCRIPT: &str = r#"
import json, os, subprocess, sys
import numpy as np
from faster_whisper import WhisperModel

model_name = os.environ.get("ZEV_WHISPER_MODEL", "base")
speaks_urdu = any(c.strip()[:2].lower() in ("hi", "ur") for c in os.environ.get("ZEV_VOICE_LANGUAGES", "").split(","))
threads = max(2, min(4, os.cpu_count() or 2))
model = WhisperModel(model_name, device="cpu", compute_type="int8", cpu_threads=threads)
print(json.dumps({"ready": True}), flush=True)

for raw_line in sys.stdin:
    line = raw_line.strip()
    if not line:
        continue
    try:
        req = json.loads(line)
        audio_path = req["path"]
        p = subprocess.run(
            ["ffmpeg", "-nostdin", "-v", "error", "-i", audio_path, "-ac", "1", "-ar", "16000", "-f", "s16le", "-"],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True
        )
        pcm = np.frombuffer(p.stdout, dtype=np.int16).astype(np.float32) / 32768.0
        if pcm.size < 800:
            print(json.dumps({"ok": True, "language": "", "text": ""}), flush=True)
            continue
        segs, info = model.transcribe(
            pcm,
            language=None,
            task="transcribe",
            beam_size=1,
            best_of=1,
            word_timestamps=False,
            vad_filter=True,
        )
        lang = getattr(info, "language", "") or ""
        prob = float(getattr(info, "language_probability", 0.0) or 0.0)
        if lang == "hi" or (lang != "en" and prob < 0.85 and speaks_urdu):
            # Whisper base notoriously translates Hindi/Urdu to broken English when language="hi".
            # Re-transcribing with language="ur" keeps faithful Urdu script for DeepSeek Roman Urdu cleanup.
            segs, _ = model.transcribe(
                pcm,
                language="ur",
                task="transcribe",
                beam_size=1,
                best_of=1,
                word_timestamps=False,
                vad_filter=True,
            )
            lang = "ur"
        text = " ".join(s.text.strip() for s in segs if s.text).strip()
        print(json.dumps({"ok": True, "language": lang, "text": text}), flush=True)
    except Exception as e:
        print(json.dumps({"ok": False, "error": str(e)}), flush=True)
"#;

struct WarmWhisperWorker {
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

fn warm_whisper_slot() -> &'static Mutex<Option<WarmWhisperWorker>> {
    static WORKER: OnceLock<Mutex<Option<WarmWhisperWorker>>> = OnceLock::new();
    WORKER.get_or_init(|| Mutex::new(None))
}

fn python_candidates() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(p) = std::env::var("ZEV_WHISPER_PYTHON") {
        if !p.trim().is_empty() {
            out.push(p.trim().to_string());
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        out.push(format!("{home}/.local/whisper-venv/bin/python3"));
    }
    out.push("python3".into());
    out
}

async fn spawn_warm_whisper() -> Result<WarmWhisperWorker, String> {
    let mut last_err = String::from("No Python with faster-whisper found");
    for py in python_candidates() {
        if py.starts_with('/') && !Path::new(&py).is_file() {
            continue;
        }
        let mut child = match tokio::process::Command::new(&py)
            .args(["-u", "-c", WARM_WHISPER_WORKER_SCRIPT])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                last_err = format!("{py}: {e}");
                continue;
            }
        };
        let stdin = match child.stdin.take() {
            Some(s) => s,
            None => continue,
        };
        let stdout_raw = match child.stdout.take() {
            Some(s) => s,
            None => continue,
        };
        let mut stdout = BufReader::new(stdout_raw);
        let mut ready_line = String::new();
        let read_res = tokio::time::timeout(Duration::from_secs(20), stdout.read_line(&mut ready_line)).await;
        match read_res {
            Ok(Ok(n)) if n > 0 && ready_line.contains("ready") => {
                return Ok(WarmWhisperWorker {
                    _child: child,
                    stdin,
                    stdout,
                });
            }
            _ => {
                let _ = child.kill().await;
                last_err = format!("{py}: worker failed to initialize faster-whisper");
            }
        }
    }
    Err(last_err)
}

async fn transcribe_warm_local_whisper(audio_path: &Path) -> Result<String, String> {
    let mut guard = warm_whisper_slot().lock().await;
    if guard.is_none() {
        *guard = Some(spawn_warm_whisper().await?);
    }
    let req_line = format!("{}\n", json!({ "path": audio_path.to_string_lossy() }));
    for attempt in 0..2 {
        if guard.is_none() {
            *guard = Some(spawn_warm_whisper().await?);
        }
        let worker = guard.as_mut().unwrap();
        if worker.stdin.write_all(req_line.as_bytes()).await.is_err()
            || worker.stdin.flush().await.is_err()
        {
            *guard = None;
            if attempt == 0 {
                continue;
            }
            return Err("Warm local Whisper worker pipe closed".into());
        }
        let mut resp = String::new();
        match tokio::time::timeout(Duration::from_secs(20), worker.stdout.read_line(&mut resp)).await {
            Ok(Ok(n)) if n > 0 => {
                let v: Value = serde_json::from_str(resp.trim())
                    .map_err(|e| format!("Invalid warm Whisper JSON: {e}"))?;
                if v["ok"].as_bool() == Some(true) {
                    return Ok(v["text"].as_str().unwrap_or("").trim().to_string());
                }
                return Err(v["error"].as_str().unwrap_or("Local Whisper error").to_string());
            }
            _ => {
                *guard = None;
                if attempt == 0 {
                    continue;
                }
                return Err("Warm local Whisper worker timed out".into());
            }
        }
    }
    Err("Warm local Whisper failed".into())
}

async fn transcribe_audio(data_dir: &Path, filename: &str, bytes: &[u8]) -> Result<(String, &'static str), String> {
    let mut errors: Vec<String> = Vec::new();

    // 1) Gemini's speech model when its key is set (the same key live voice typing uses)
    if let Some(key) = integrations::gemini_api_key(data_dir) {
        match transcribe_gemini_audio(&key, filename, bytes).await {
            Ok(text) => return Ok((text, "gemini")),
            Err(e) => errors.push(format!("Gemini: {e}")),
        }
    }

    // 2) ElevenLabs Scribe v2 (fastest cloud multilingual STT, great Urdu + English)
    if let Some(key) = voice::resolve_elevenlabs_key(data_dir) {
        match transcribe_elevenlabs(&key, filename, bytes).await {
            Ok(text) => return Ok((text, "elevenlabs_scribe")),
            Err(e) => errors.push(format!("ElevenLabs: {e}")),
        }
    }

    // 3) Groq / OpenAI Whisper if configured in AI connections
    if let Ok(conns) = ai::providers(data_dir) {
        for c in conns {
            let u = c.base_url.to_ascii_lowercase();
            if c.kind == "openai" && !c.key.trim().is_empty() && (u.contains("groq.com") || u.contains("api.openai.com")) {
                match transcribe_openai_whisper(&c, filename, bytes).await {
                    Ok(text) => {
                        return Ok((
                            text,
                            if u.contains("groq.com") {
                                "groq_whisper"
                            } else {
                                "openai_whisper"
                            },
                        ));
                    }
                    Err(e) => errors.push(format!("Whisper: {e}")),
                }
            }
        }
    }

    // 4) Free local warm faster-whisper fallback (with hi->ur non-translation guard)
    if !errors.is_empty() {
        eprintln!("[voice-typing] cloud STT failed ({}); falling back to warm_local_whisper", errors.join(" | "));
    }
    let ext = filename
        .rsplit('.')
        .next()
        .filter(|e| e.len() <= 6 && e.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or("m4a");
    let tmp_path = std::env::temp_dir().join(format!(
        "zev-vt-{}-{}.{ext}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    tokio::fs::write(&tmp_path, bytes)
        .await
        .map_err(|e| format!("Failed to stage audio for local Whisper: {e}"))?;
    let warm_res = transcribe_warm_local_whisper(&tmp_path).await;
    let res = match warm_res {
        Ok(text) => Ok((text, "warm_local_whisper")),
        Err(warm_err) => match voice::local_transcribe_whisper(&tmp_path, Some("ur")).await {
            Ok((_, text, _)) => Ok((text, "local_whisper")),
            Err(e) => {
                errors.push(warm_err);
                errors.push(e);
                Err(errors.join(" | "))
            }
        },
    };
    let _ = tokio::fs::remove_file(&tmp_path).await;
    res
}

pub fn cleanup_max_tokens(raw_text: &str) -> u32 {
    let words = raw_text.split_whitespace().count() as u32;
    let chars = raw_text.chars().count() as u32;
    (words.saturating_mul(6).max(chars.saturating_mul(4))).clamp(1024, 4096)
}

pub fn count_meaningful_words(text: &str) -> usize {
    text.split_whitespace()
        .filter(|w| {
            let trimmed = w.trim_matches(|c: char| !c.is_alphanumeric());
            if trimmed.is_empty() {
                return false;
            }
            let lower = trimmed.to_ascii_lowercase();
            !matches!(lower.as_str(), "uh" | "um" | "umm" | "aa" | "aaa" | "uu" | "hmm" | "hm" | "ah" | "er")
        })
        .count()
}

/// Returns true if the cleaned transcript dropped >25% of meaningful words on an input with >=5 words.
pub fn is_suspiciously_short(raw: &str, cleaned: &str) -> bool {
    let raw_words = count_meaningful_words(raw);
    if raw_words < 5 {
        return false;
    }
    let clean_words = count_meaningful_words(cleaned);
    clean_words.saturating_mul(4) < raw_words.saturating_mul(3)
}

fn is_mostly_latin(text: &str) -> bool {
    let mut latin = 0usize;
    let mut non_latin_alpha = 0usize;
    for c in text.chars() {
        if c.is_ascii_alphabetic() {
            latin += 1;
        } else if c.is_alphabetic() {
            non_latin_alpha += 1;
        }
    }
    latin > 0 && latin >= non_latin_alpha.saturating_mul(2)
}

pub fn pick_safer_cleanup(raw: &str, first: &str, retry: Option<&str>) -> String {
    let best_cleaned = match retry {
        Some(r) if count_meaningful_words(r) > count_meaningful_words(first) => r,
        _ => first,
    };
    let raw_words = count_meaningful_words(raw);
    let best_words = count_meaningful_words(best_cleaned);
    if raw_words >= 5 && best_words.saturating_mul(10) < raw_words.saturating_mul(7) && is_mostly_latin(raw) {
        return raw.trim().to_string();
    }
    best_cleaned.to_string()
}

pub fn build_cleanup_request(
    api_model: &str,
    raw_text: &str,
    reasoning_effort: Option<&str>,
) -> Value {
    build_cleanup_request_with_prompt(api_model, raw_text, reasoning_effort, VOICE_TYPING_SYSTEM_PROMPT, cleanup_max_tokens(raw_text))
}

fn build_cleanup_request_with_prompt(
    api_model: &str,
    raw_text: &str,
    reasoning_effort: Option<&str>,
    system_prompt: &str,
    max_tokens: u32,
) -> Value {
    let mut body = json!({
        "model": api_model,
        "temperature": 0.0,
        "max_tokens": max_tokens,
        "stream": false,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": raw_text }
        ]
    });
    if let Some(effort) = reasoning_effort {
        body["reasoning_effort"] = json!(effort);
    }
    body
}

struct CleanupReply {
    text: String,
    finish_reason: String,
}

async fn send_cleanup_request(
    target: &CleanupTarget,
    raw_text: &str,
    reasoning_effort: Option<&str>,
    system_prompt: &str,
    max_tokens: u32,
) -> Result<CleanupReply, (u16, String)> {
    let client = http_client().map_err(|e| (0, e))?;
    let url = format!("{}/chat/completions", target.connection.base_url.trim_end_matches('/'));
    let body = build_cleanup_request_with_prompt(&target.api_model, raw_text, reasoning_effort, system_prompt, max_tokens);

    let res = client
        .post(url)
        .bearer_auth(&target.connection.key)
        .json(&body)
        .send()
        .await
        .map_err(|e| (0, format!("Cleanup model unreachable: {e}")))?;
    let status = res.status();
    let raw = res.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err((status.as_u16(), format!("Cleanup model HTTP {}", status.as_u16())));
    }
    let v: Value = serde_json::from_str(&raw).map_err(|_| (0, "Invalid cleanup model JSON".to_string()))?;
    let content = v["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let finish_reason = v["choices"][0]["finish_reason"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let cleaned = normalize_cleaned_text(&content);
    if cleaned.is_empty() {
        return Err((0, "Cleanup model returned empty text".to_string()));
    }
    Ok(CleanupReply { text: cleaned, finish_reason })
}

pub(crate) async fn cleanup_transcript(target: &CleanupTarget, raw_text: &str) -> Result<String, String> {
    let max_tok = cleanup_max_tokens(raw_text);
    let effort = cleanup_effort(target);
    // DeepSeek V4 defaults to high reasoning effort unless told otherwise, which adds seconds
    // of hidden thinking on short prompts. Ask for low first and fall back if rejected.
    let first = match send_cleanup_request(target, raw_text, effort, VOICE_TYPING_SYSTEM_PROMPT, max_tok).await {
        Ok(reply) => reply,
        Err((400 | 422 | 0, _)) if effort.is_some() => send_cleanup_request(target, raw_text, None, VOICE_TYPING_SYSTEM_PROMPT, max_tok)
            .await
            .map_err(|(_, msg)| msg)?,
        Err((_, msg)) => return Err(msg),
    };

    if first.finish_reason == "length" || is_suspiciously_short(raw_text, &first.text) {
        let strict_prompt = format!("{VOICE_TYPING_SYSTEM_PROMPT}{STRICT_PRESERVE_ADDENDUM}");
        let retry_tok = max_tok.saturating_mul(2).clamp(2048, 4096);
        eprintln!(
            "[voice-typing] cleanup guard triggered (finish_reason={}, raw_words={}, out_words={}); retrying with strict word-preservation",
            first.finish_reason,
            count_meaningful_words(raw_text),
            count_meaningful_words(&first.text)
        );
        let retry = match send_cleanup_request(target, raw_text, effort, &strict_prompt, retry_tok).await {
            Ok(r) => Some(r.text),
            Err(_) => send_cleanup_request(target, raw_text, None, &strict_prompt, retry_tok)
                .await
                .ok()
                .map(|r| r.text),
        };
        return Ok(pick_safer_cleanup(raw_text, &first.text, retry.as_deref()));
    }

    Ok(first.text)
}

/// Cuts a transcript into pieces of about `size` words, after a full stop where there is one
/// near the end of a piece. Nothing is dropped and the order stays.
pub fn clean_pieces(text: &str, size: usize) -> Vec<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut out = Vec::new();
    let mut at = 0;
    while at < words.len() {
        // A small rest joins the last piece instead of standing alone.
        let end = if words.len() - at <= size + size / 3 {
            words.len()
        } else {
            let full = at + size;
            (at + size * 2 / 3..full)
                .rev()
                .find(|i| words[*i].ends_with(['.', '?', '!', '۔', '؟', '।']))
                .map_or(full, |i| i + 1)
        };
        out.push(words[at..end].join(" "));
        at = end;
    }
    out
}

/// Cleans a transcript of any length. The pieces run side by side, so two minutes of speech take
/// about as long as ten seconds of it, and a piece that fails keeps the words as heard.
pub(crate) async fn clean_text(target: &CleanupTarget, raw: &str) -> String {
    use futures_util::StreamExt;
    let done: Vec<String> = futures_util::stream::iter(clean_pieces(raw, CLEAN_WORDS))
        .map(|piece| async move {
            let clean = match tokio::time::timeout(CLEAN_PIECE_WAIT, cleanup_transcript(target, &piece)).await {
                Ok(Ok(t)) => normalize_cleaned_text(&t),
                Ok(Err(e)) => {
                    eprintln!("[voice-typing] cleanup failed ({}): {e}", target.route_id);
                    String::new()
                }
                Err(_) => {
                    eprintln!("[voice-typing] cleanup of a piece took too long ({})", target.route_id);
                    String::new()
                }
            };
            if clean.is_empty() { piece } else { clean }
        })
        .buffered(CLEAN_AT_ONCE)
        .collect()
        .await;
    done.join(" ")
}

/// POST /api/voice-typing/clean
/// Fast text-only cleanup path for real-time on-device / browser SpeechRecognition transcripts.
pub async fn handle_clean(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Res<Json<Value>> {
    owner_request(&headers)?;
    let started = Instant::now();
    let trimmed_raw = payload["text"].as_str().unwrap_or("").trim();
    if trimmed_raw.is_empty() {
        return Ok(Json(json!({
            "ok": true,
            "text": "",
            "raw": "",
            "stt": "client_realtime",
            "stt_ms": 0,
            "cleanup_ms": 0,
            "ms": started.elapsed().as_millis() as u64,
        })));
    }
    if trimmed_raw.len() > 32_000 {
        return Err(bad("Transcript is too long"));
    }

    let target = resolve_cleanup_target(&app.cfg.data_dir);

    let (final_text, used_model) = match target {
        Some(t) => (clean_text(&t, trimmed_raw).await, t.route_id),
        None => (trimmed_raw.to_string(), "none".to_string()),
    };
    let cleanup_ms = started.elapsed().as_millis() as u64;
    eprintln!(
        "[voice-typing/clean] stt=0ms (client_realtime) cleanup={cleanup_ms}ms ({used_model}) total={cleanup_ms}ms raw_chars={} out_chars={}",
        trimmed_raw.chars().count(),
        final_text.chars().count()
    );

    Ok(Json(json!({
        "ok": true,
        "text": final_text,
        "raw": trimmed_raw,
        "stt": "client_realtime",
        "model": used_model,
        "stt_ms": 0,
        "cleanup_ms": cleanup_ms,
        "ms": cleanup_ms,
    })))
}

/// POST /api/voice-typing
/// Accepts multipart/form-data (field "audio" or "file") OR raw audio body with Content-Type.
pub async fn handle(State(app): State<AppState>, headers: HeaderMap, body: Bytes) -> Res<Json<Value>> {
    owner_request(&headers)?;
    let started = Instant::now();
    if body.len() > VOICE_TYPING_MAX_BYTES {
        return Err(bad("Audio clip is too large (max 25 MB)"));
    }
    if body.len() < MIN_AUDIO_BYTES {
        return Ok(Json(json!({
            "ok": true,
            "text": "",
            "raw": "",
            "stt_ms": 0,
            "cleanup_ms": 0,
            "ms": started.elapsed().as_millis() as u64,
        })));
    }

    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("audio/m4a");

    let (filename, audio_bytes) = if content_type.to_ascii_lowercase().starts_with("multipart/form-data") {
        let (name, _ct, bytes) = parse_multipart_audio(content_type, &body).map_err(bad)?;
        (name, bytes)
    } else {
        let ext = extension_for_content_type(content_type);
        (format!("voice.{ext}"), body.to_vec())
    };

    if audio_bytes.len() < MIN_AUDIO_BYTES {
        return Ok(Json(json!({
            "ok": true,
            "text": "",
            "raw": "",
            "stt_ms": 0,
            "cleanup_ms": 0,
            "ms": started.elapsed().as_millis() as u64,
        })));
    }

    let stt_started = Instant::now();
    let (raw_transcript, stt_engine) = transcribe_audio(&app.cfg.data_dir, &filename, &audio_bytes)
        .await
        .map_err(bad)?;
    let stt_ms = stt_started.elapsed().as_millis() as u64;

    let trimmed_raw = raw_transcript.trim();
    if trimmed_raw.is_empty() {
        let total_ms = started.elapsed().as_millis() as u64;
        eprintln!("[voice-typing] stt={stt_ms}ms ({stt_engine}) cleanup=0ms total={total_ms}ms (empty)");
        return Ok(Json(json!({
            "ok": true,
            "text": "",
            "raw": "",
            "stt": stt_engine,
            "stt_ms": stt_ms,
            "cleanup_ms": 0,
            "ms": total_ms,
        })));
    }

    let target = resolve_cleanup_target(&app.cfg.data_dir);

    let cleanup_started = Instant::now();
    let (final_text, used_model) = match target {
        Some(t) => (clean_text(&t, trimmed_raw).await, t.route_id),
        None => (trimmed_raw.to_string(), "none".to_string()),
    };
    let cleanup_ms = cleanup_started.elapsed().as_millis() as u64;
    let total_ms = started.elapsed().as_millis() as u64;
    eprintln!(
        "[voice-typing] stt={stt_ms}ms ({stt_engine}) cleanup={cleanup_ms}ms ({used_model}) total={total_ms}ms raw_chars={} out_chars={}",
        trimmed_raw.chars().count(),
        final_text.chars().count()
    );

    Ok(Json(json!({
        "ok": true,
        "text": final_text,
        "raw": trimmed_raw,
        "stt": stt_engine,
        "model": used_model,
        "stt_ms": stt_ms,
        "cleanup_ms": cleanup_ms,
        "ms": total_ms,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn normalizes_quotes_fences_and_think_tags() {
        assert_eq!(normalize_cleaned_text("  \"Yaar ek feature add karo\"  "), "Yaar ek feature add karo");
        assert_eq!(normalize_cleaned_text("<think>internal</think> Check karo server status."), "Check karo server status.");
        assert_eq!(normalize_cleaned_text("```text\nFix the APK build\n```"), "Fix the APK build");
    }

    #[test]
    fn maps_audio_content_types_to_extensions() {
        assert_eq!(extension_for_content_type("audio/webm;codecs=opus"), "webm");
        assert_eq!(extension_for_content_type("audio/mp4"), "m4a");
        assert_eq!(extension_for_content_type("audio/ogg"), "ogg");
        assert_eq!(extension_for_content_type("audio/wav"), "wav");
    }

    #[test]
    fn parses_multipart_audio_field() {
        let ct = "multipart/form-data; boundary=----ZevBound";
        let payload = b"------ZevBound\r\nContent-Disposition: form-data; name=\"audio\"; filename=\"clip.webm\"\r\nContent-Type: audio/webm\r\n\r\nAUDIOBYTES12345\r\n------ZevBound--\r\n";
        let (name, part_ct, data) = parse_multipart_audio(ct, payload).unwrap();
        assert_eq!(name, "clip.webm");
        assert_eq!(part_ct, "audio/webm");
        assert_eq!(data, b"AUDIOBYTES12345");
    }

    #[test]
    fn a_gemini_key_alone_cleans_dictation() {
        let dir = std::env::temp_dir().join(format!("zev-gemini-clean-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        integrations::save_stored(&dir, &integrations::StoredIntegrations { gemini_api_key: "test-key".into(), ..Default::default() }).unwrap();
        let target = resolve_cleanup_target(&dir).expect("Gemini cleans");
        assert_eq!((target.connection.base_url.as_str(), target.api_model.as_str()), (GEMINI_OPENAI_BASE, GEMINI_CLEANUP_MODEL));
        assert_eq!(cleanup_effort(&target), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn picks_deepseek_v41_flash_1214_first() {
        let conns = vec![
            Connection {
                id: "openai".into(),
                name: "OpenAI".into(),
                kind: "openai".into(),
                base_url: "https://api.openai.com/v1".into(),
                key: "k1".into(),
                models: vec!["gpt-4o-mini".into()],
            },
            Connection {
                id: "zev-custom".into(),
                name: "Custom".into(),
                kind: "openai".into(),
                base_url: "https://custom.test/v1".into(),
                key: "k2".into(),
                models: vec!["deepseek-ai/deepseek-v4.1-flash-1214".into(), "other-model".into()],
            },
        ];
        let picked = pick_cleanup_target(&conns, &BTreeMap::new()).unwrap();
        assert_eq!(picked.route_id, "zev-custom/deepseek-ai/deepseek-v4.1-flash-1214");
        assert_eq!(picked.api_model, "deepseek-ai/deepseek-v4.1-flash-1214");
    }

    #[test]
    fn system_prompt_enforces_strict_roman_urdu_no_translation_and_examples() {
        assert!(VOICE_TYPING_SYSTEM_PROMPT.contains("NEVER translate Urdu or Hindi into English"));
        assert!(VOICE_TYPING_SYSTEM_PROMPT.contains("Pakistani Roman Urdu"));
        assert!(VOICE_TYPING_SYSTEM_PROMPT.contains("Hello, kya haal hai aapke, theek hain aap?"));
        assert!(VOICE_TYPING_SYSTEM_PROMPT.contains("Yaar yeh Android app pe ek feature add karo"));
        assert!(VOICE_TYPING_SYSTEM_PROMPT.contains("Do NOT rewrite, summarize"));
    }

    #[test]
    fn cleanup_request_sets_low_reasoning_effort_and_tight_max_tokens() {
        let body = build_cleanup_request("deepseek-ai/deepseek-v4.1-flash-1214", "ہیلو، کیا حال ہے؟", Some("low"));
        assert_eq!(body["reasoning_effort"], "low");
        assert_eq!(body["temperature"], 0.0);
        assert_eq!(body["max_tokens"], 1024);
        assert!(cleanup_max_tokens(&"word ".repeat(300)) >= 1800);
        assert!(body.get("tools").is_none());

        let plain = build_cleanup_request("deepseek-ai/deepseek-v4.1-flash-1214", "short", None);
        assert!(plain.get("reasoning_effort").is_none());
    }

    #[test]
    fn word_preservation_guard_catches_dropped_words_and_preserves_full_text() {
        let raw = "bhai voice typing karta hoon to wo shuru beech aur end ke do teen chaar lafz kaat deta hai isko theek kar do";
        let cut = "voice typing end ke lafz kaat deta hai";
        let good = "Bhai voice typing karta hoon to wo shuru, beech aur end ke do teen chaar lafz kaat deta hai, isko theek kar do.";
        assert!(is_suspiciously_short(raw, cut));
        assert!(!is_suspiciously_short(raw, good));
        assert!(!is_suspiciously_short("hello kya haal", "hello kya"));
        assert_eq!(pick_safer_cleanup(raw, cut, Some(good)), good);
        assert_eq!(pick_safer_cleanup(raw, cut, Some("voice typing theek karo")), raw);
    }

    #[tokio::test]
    #[ignore]
    async fn bench_live_voice_typing() {
        let data_dir = std::path::PathBuf::from(
            std::env::var("DATA_DIR").unwrap_or_else(|_| "/home/zev/.local/share/zev/data".into()),
        );
        let audio_path = std::env::var("TEST_AUDIO_PATH").unwrap_or_else(|_| "/tmp/test_urdu.m4a".into());
        let bytes = std::fs::read(&audio_path).expect("read test audio");
        let connections = ai::providers(&data_dir).unwrap_or_default();
        let extra = ai::extra_models(&data_dir);
        let target = pick_cleanup_target(&connections, &extra).expect("cleanup target");

        // 1) Fast text-only real-time path (/api/voice-typing/clean)
        for sample in [
            "ہیلو، کیا حال ہے آپ کے، ٹھیک ہیں آپ؟",
            "हेलो, क्या हाल है आपके, ठीक हैं आप?",
        ] {
            let t0 = Instant::now();
            let cleaned = cleanup_transcript(&target, sample).await.expect("cleanup");
            println!("CLEAN_ONLY ({}ms): {sample} -> {cleaned}", t0.elapsed().as_millis());
        }

        // 2) Full audio path (/api/voice-typing) — run twice (cold + warm worker)
        for run in 1..=2 {
            let t0 = Instant::now();
            let (raw, stt_engine) = transcribe_audio(&data_dir, "test_urdu.m4a", &bytes)
                .await
                .expect("transcribe_audio");
            let stt_ms = t0.elapsed().as_millis();
            let t1 = Instant::now();
            let cleaned = cleanup_transcript(&target, &raw).await.expect("cleanup_transcript");
            let cleanup_ms = t1.elapsed().as_millis();
            let total_ms = t0.elapsed().as_millis();
            println!(
                "AUDIO_RUN_{run}: engine={stt_engine} stt_ms={stt_ms} cleanup_ms={cleanup_ms} total_ms={total_ms} | raw={raw:?} | cleaned={cleaned:?}"
            );
        }
    }

    #[test]
    fn long_text_is_cut_into_pieces_without_losing_a_word() {
        let text: String = (0..205)
            .map(|i| if i == 50 { "ruko.".to_string() } else { format!("w{i}") })
            .collect::<Vec<_>>()
            .join(" ");
        let pieces = clean_pieces(&text, 60);
        assert_eq!(pieces.join(" "), text);
        assert!(pieces[0].ends_with("ruko."), "cuts after a full stop near the end");
        assert!(pieces.iter().all(|p| p.split_whitespace().count() <= 80));
        assert_eq!(clean_pieces("bas itna", 60), vec!["bas itna"]);
        assert!(clean_pieces("  ", 60).is_empty());
    }

    #[tokio::test]
    async fn long_text_survives_a_dead_cleanup_model() {
        let target = CleanupTarget {
            connection: Connection {
                id: "x".into(),
                name: "x".into(),
                kind: "openai".into(),
                base_url: "http://127.0.0.1:9".into(),
                key: "k".into(),
                models: vec![],
            },
            api_model: "m".into(),
            route_id: "x/m".into(),
        };
        let text = vec!["lafz"; 150].join(" ");
        assert_eq!(clean_text(&target, &text).await, text);
    }

    #[test]
    fn the_speech_model_gets_its_own_settings_and_no_prompt() {
        let v = gemini_audio_request("gemini-transcribe-1", "audio/wav", "QQ==");
        assert_eq!(v["contents"][0]["parts"].as_array().unwrap().len(), 1);
        assert!(v["generationConfig"]["audioTranscriptionConfig"]["customVocabulary"].is_array());
        let v = gemini_audio_request("gemini-3.5-flash-lite", "audio/wav", "QQ==");
        assert_eq!(v["contents"][0]["parts"].as_array().unwrap().len(), 2);
        assert!(v["generationConfig"]["maxOutputTokens"].as_u64().unwrap() >= 8192);
    }
}
