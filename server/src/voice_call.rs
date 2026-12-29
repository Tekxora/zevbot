//! Full-duplex Gemini Live Calling Engine, verified model fallback chain, per-bot voice &
//! personality settings, cached voice previews, and inline live visual artifacts.
//!
//! Endpoint contract:
//! - GET  /api/voice/catalog          -> verified Gemini Live models + 30 official voices
//! - POST /api/voice/preview          -> cached WAV audio sample for any official voice
//! - GET  /api/bots/{id}/voice        -> read per-bot voice & personality settings
//! - PUT  /api/bots/{id}/voice        -> update per-bot voice & personality settings
//! - GET  /api/voice/call?bot_id={id} -> full-duplex bidirectional WebSocket live call

use crate::{AppState, db::Db, http, integrations, owner_auth, owner_request};
use axum::{
    Json,
    extract::{
        Path, Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::{self, client::IntoClientRequest};

const BIDI_ENDPOINT: &str = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
const GEMINI_REST_BASE: &str = "https://generativelanguage.googleapis.com/v1beta/models";

/// Verified Gemini Live API bidirectional audio models (official Google AI docs, Dec 2026),
/// ordered newest/best first with Gemini 2.5 Flash Live kept strictly as final legacy fallback.
#[derive(Clone, Debug, Serialize)]
pub struct LiveModelInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub tier: &'static str,
    pub free_tier_tpm: u32,
    pub supports_thinking: bool,
}

pub const DEFAULT_LIVE_MODELS: &[LiveModelInfo] = &[
    LiveModelInfo {
        id: "gemini-live-1",
        label: "Gemini Live 1",
        tier: "primary",
        free_tier_tpm: 65_000,
        supports_thinking: true,
    },
    LiveModelInfo {
        id: "gemini-4-live",
        label: "Gemini 4 Live",
        tier: "fallback",
        free_tier_tpm: 65_000,
        supports_thinking: true,
    },
    LiveModelInfo {
        id: "gemini-3.8-live",
        label: "Gemini 3.8 Live",
        tier: "fallback",
        free_tier_tpm: 65_000,
        supports_thinking: false,
    },
    LiveModelInfo {
        id: "gemini-3.8-live-extended-thinking",
        label: "Gemini 3.8 Live Extended Thinking",
        tier: "fallback",
        free_tier_tpm: 65_000,
        supports_thinking: true,
    },
    LiveModelInfo {
        id: "gemini-3.1-flash-live-preview",
        label: "Gemini 3.1 Flash Live Preview",
        tier: "fallback",
        free_tier_tpm: 65_000,
        supports_thinking: true,
    },
    LiveModelInfo {
        id: "gemini-2.5-flash-native-audio-preview-12-2025",
        label: "Gemini 2.5 Flash Live (Legacy Fallback)",
        tier: "legacy_fallback",
        free_tier_tpm: 65_000,
        supports_thinking: false,
    },
];

/// Verified Gemini TTS models used for audio voice previews (newest/lightest first).
pub const PREVIEW_TTS_MODELS: &[&str] = &[
    "gemini-3.8-flash-lite-tts",
    "gemini-3.8-flash-tts",
    "gemini-3.1-flash-tts-preview",
    "gemini-2.5-flash-preview-tts",
];

#[derive(Clone, Debug, Serialize)]
pub struct VoiceCatalogEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub gender: &'static str,
    pub tone: &'static str,
}

/// Official 30 featured Gemini Prebuilt Voices (verified from ai.google.dev/gemini-api/docs/speech-generation).
pub const OFFICIAL_VOICES: &[VoiceCatalogEntry] = &[
    VoiceCatalogEntry { id: "Aoede", name: "Aoede", gender: "female", tone: "Breezy" },
    VoiceCatalogEntry { id: "Zephyr", name: "Zephyr", gender: "female", tone: "Bright" },
    VoiceCatalogEntry { id: "Kore", name: "Kore", gender: "female", tone: "Firm" },
    VoiceCatalogEntry { id: "Leda", name: "Leda", gender: "female", tone: "Youthful" },
    VoiceCatalogEntry { id: "Callirrhoe", name: "Callirrhoe", gender: "female", tone: "Easy-going" },
    VoiceCatalogEntry { id: "Autonoe", name: "Autonoe", gender: "female", tone: "Bright" },
    VoiceCatalogEntry { id: "Despina", name: "Despina", gender: "female", tone: "Smooth" },
    VoiceCatalogEntry { id: "Erinome", name: "Erinome", gender: "female", tone: "Clear" },
    VoiceCatalogEntry { id: "Laomedeia", name: "Laomedeia", gender: "female", tone: "Upbeat" },
    VoiceCatalogEntry { id: "Achernar", name: "Achernar", gender: "female", tone: "Soft" },
    VoiceCatalogEntry { id: "Gacrux", name: "Gacrux", gender: "female", tone: "Mature" },
    VoiceCatalogEntry { id: "Pulcherrima", name: "Pulcherrima", gender: "female", tone: "Forward" },
    VoiceCatalogEntry { id: "Vindemiatrix", name: "Vindemiatrix", gender: "female", tone: "Gentle" },
    VoiceCatalogEntry { id: "Sulafat", name: "Sulafat", gender: "female", tone: "Warm" },
    VoiceCatalogEntry { id: "Puck", name: "Puck", gender: "male", tone: "Upbeat" },
    VoiceCatalogEntry { id: "Charon", name: "Charon", gender: "male", tone: "Informative" },
    VoiceCatalogEntry { id: "Fenrir", name: "Fenrir", gender: "male", tone: "Excitable" },
    VoiceCatalogEntry { id: "Orus", name: "Orus", gender: "male", tone: "Firm" },
    VoiceCatalogEntry { id: "Enceladus", name: "Enceladus", gender: "male", tone: "Breathy" },
    VoiceCatalogEntry { id: "Iapetus", name: "Iapetus", gender: "male", tone: "Clear" },
    VoiceCatalogEntry { id: "Umbriel", name: "Umbriel", gender: "male", tone: "Easy-going" },
    VoiceCatalogEntry { id: "Algieba", name: "Algieba", gender: "male", tone: "Smooth" },
    VoiceCatalogEntry { id: "Algenib", name: "Algenib", gender: "male", tone: "Gravelly" },
    VoiceCatalogEntry { id: "Rasalgethi", name: "Rasalgethi", gender: "male", tone: "Informative" },
    VoiceCatalogEntry { id: "Alnilam", name: "Alnilam", gender: "male", tone: "Firm" },
    VoiceCatalogEntry { id: "Schedar", name: "Schedar", gender: "male", tone: "Even" },
    VoiceCatalogEntry { id: "Achird", name: "Achird", gender: "male", tone: "Friendly" },
    VoiceCatalogEntry { id: "Zubenelgenubi", name: "Zubenelgenubi", gender: "male", tone: "Casual" },
    VoiceCatalogEntry { id: "Sadachbia", name: "Sadachbia", gender: "male", tone: "Lively" },
    VoiceCatalogEntry { id: "Sadaltager", name: "Sadaltager", gender: "male", tone: "Knowledgeable" },
];

fn default_voice_name() -> String {
    "Aoede".to_string()
}

fn default_voice_gender() -> String {
    "female".to_string()
}

/// Per-bot voice and live-calling personality settings.
/// Backward-compatible: missing fields cleanly deserialize to safe defaults.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotVoiceSettings {
    #[serde(default = "default_voice_name")]
    pub voice_name: String,
    #[serde(default = "default_voice_gender")]
    pub voice_gender: String,
    #[serde(default)]
    pub voice_style: String,
    #[serde(default)]
    pub live_models: Vec<String>,
}

impl Default for BotVoiceSettings {
    fn default() -> Self {
        Self {
            voice_name: default_voice_name(),
            voice_gender: default_voice_gender(),
            voice_style: String::new(),
            live_models: Vec::new(),
        }
    }
}

impl BotVoiceSettings {
    pub fn sanitized(mut self) -> Self {
        let valid_voice = OFFICIAL_VOICES
            .iter()
            .find(|v| v.id.eq_ignore_ascii_case(self.voice_name.trim()));
        if let Some(v) = valid_voice {
            self.voice_name = v.id.to_string();
            if !matches!(self.voice_gender.as_str(), "female" | "male" | "neutral") {
                self.voice_gender = v.gender.to_string();
            }
        } else {
            self.voice_name = default_voice_name();
            self.voice_gender = default_voice_gender();
        }
        if !matches!(self.voice_gender.as_str(), "female" | "male" | "neutral") {
            self.voice_gender = default_voice_gender();
        }
        self.voice_style = self.voice_style.trim().chars().take(400).collect();
        self.live_models = self
            .live_models
            .into_iter()
            .map(|m| m.trim().trim_start_matches("models/").to_string())
            .filter(|m| !m.is_empty() && m.len() <= 80)
            .collect();
        self
    }
}

fn pref_key(bot_id: &str) -> String {
    format!("bot_voice:{bot_id}")
}

pub fn get_bot_voice(db: &Db, bot_id: &str) -> BotVoiceSettings {
    let raw = db.permission(&pref_key(bot_id), "");
    if raw.is_empty() {
        return BotVoiceSettings::default();
    }
    serde_json::from_str::<BotVoiceSettings>(&raw)
        .map(BotVoiceSettings::sanitized)
        .unwrap_or_default()
}

pub fn save_bot_voice(db: &Db, bot_id: &str, settings: BotVoiceSettings) -> Result<BotVoiceSettings, String> {
    let clean = settings.sanitized();
    let encoded = serde_json::to_string(&clean).map_err(|e| e.to_string())?;
    db.set_permission(&pref_key(bot_id), &encoded)
        .map_err(|e| e.to_string())?;
    Ok(clean)
}

/// Builds the ordered Gemini Live fallback chain for a bot.
/// Always places custom bot models first (if configured), followed by all verified defaults
/// without duplicates, keeping gemini-2.5-flash-native-audio-preview-12-2025 last.
pub fn effective_fallback_chain(settings: &BotVoiceSettings) -> Vec<String> {
    let mut chain = Vec::new();
    for m in &settings.live_models {
        let clean = m.trim().trim_start_matches("models/").to_string();
        if !clean.is_empty() && !chain.contains(&clean) {
            chain.push(clean);
        }
    }
    for m in DEFAULT_LIVE_MODELS {
        let id = m.id.to_string();
        if !chain.contains(&id) {
            chain.push(id);
        }
    }
    chain
}

/// Detects quota, 429, TPM exhaustion, or transient upstream errors that should trigger
/// silent failover to the next verified Gemini Live model in the chain.
pub fn should_failover_error(err: &str) -> bool {
    let l = err.to_lowercase();
    l.contains("429")
        || l.contains("resource_exhausted")
        || l.contains("quota")
        || l.contains("rate limit")
        || l.contains("tokens per minute")
        || l.contains("tpm")
        || l.contains("not found")
        || l.contains("404")
        || l.contains("unsupported")
        || l.contains("overloaded")
        || l.contains("503")
        || l.contains("closed the session")
        || l.contains("did not finish setup")
}

/// GET /api/voice/catalog — verified Gemini Live models and official voices.
pub async fn catalog() -> crate::Res {
    Ok(Json(json!({
        "models": DEFAULT_LIVE_MODELS,
        "ttsModels": PREVIEW_TTS_MODELS,
        "voices": OFFICIAL_VOICES,
        "defaults": BotVoiceSettings::default(),
    })))
}

/// GET /api/bots/{id}/voice — read per-bot voice & personality settings.
pub async fn get_voice(State(app): State<AppState>, Path(id): Path<String>) -> crate::Res {
    if app.db.bot(&id).is_none() {
        return Err(http::not_found("Bot"));
    }
    let settings = get_bot_voice(&app.db, &id);
    Ok(Json(json!({
        "botId": id,
        "voice": settings,
        "fallbackChain": effective_fallback_chain(&settings),
    })))
}

/// PUT /api/bots/{id}/voice — update per-bot voice & personality settings.
pub async fn update_voice(
    State(app): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<BotVoiceSettings>,
) -> crate::Res {
    if app.db.bot(&id).is_none() {
        return Err(http::not_found("Bot"));
    }
    let saved = save_bot_voice(&app.db, &id, body).map_err(http::bad)?;
    app.push_bot(&id);
    Ok(Json(json!({
        "ok": true,
        "botId": id,
        "voice": saved,
        "fallbackChain": effective_fallback_chain(&saved),
    })))
}

#[derive(Deserialize)]
pub struct PreviewRequest {
    pub voice_name: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub style: Option<String>,
}

fn preview_mem_cache() -> &'static Mutex<HashMap<String, (String, Vec<u8>)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (String, Vec<u8>)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Wraps raw 16-bit mono PCM into a standard canonical 44-byte RIFF/WAVE buffer.
pub fn pcm_to_wav(pcm: &[u8], sample_rate: u32) -> Vec<u8> {
    pcm_to_wav_with_params(pcm, sample_rate, 1, 16)
}

/// Wraps raw PCM into a canonical 44-byte RIFF/WAVE buffer (ensuring frame alignment).
pub fn pcm_to_wav_with_params(
    pcm: &[u8],
    sample_rate: u32,
    channels: u16,
    bits_per_sample: u16,
) -> Vec<u8> {
    let channels = channels.clamp(1, 2);
    let bits_per_sample = if bits_per_sample == 8 || bits_per_sample == 16 {
        bits_per_sample
    } else {
        16
    };
    let block_align: u16 = channels * (bits_per_sample / 8);
    let aligned_len = pcm.len() - (pcm.len() % usize::from(block_align));
    let pcm = &pcm[..aligned_len];
    let byte_rate: u32 = sample_rate * u32::from(block_align);
    let data_len = pcm.len() as u32;
    let riff_len = 36u32.saturating_add(data_len);
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_len.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(pcm);
    out
}

/// Parses `rate=<N>` or `channels=<N>` parameter from a MIME type like `audio/L16;rate=24000;channels=1`.
fn parse_mime_u32(mime: &str, key: &str) -> Option<u32> {
    let lower = mime.to_ascii_lowercase();
    for part in lower.split(';') {
        let trimmed = part.trim();
        if let Some(rest) = trimmed.strip_prefix(key)
            && let Some(val) = rest.trim().strip_prefix('=')
            && let Ok(n) = val.trim().parse::<u32>()
        {
            return Some(n);
        }
    }
    None
}

/// Normalizes any Gemini TTS audio payload (RIFF/WAVE with optional trailing metadata chunks,
/// or raw `audio/L16;rate=24000` PCM) into a clean canonical 44-byte RIFF PCM WAV.
pub fn normalize_audio_to_wav(raw: &[u8], mime: &str) -> Result<Vec<u8>, String> {
    if raw.len() >= 12 && &raw[0..4] == b"RIFF" && &raw[8..12] == b"WAVE" {
        let mut pos = 12usize;
        let mut sample_rate = 24_000u32;
        let mut channels = 1u16;
        let mut bits_per_sample = 16u16;
        let mut audio_format = 1u16;
        let mut data_slice: Option<&[u8]> = None;

        while pos + 8 <= raw.len() {
            let chunk_id = &raw[pos..pos + 4];
            let chunk_size = u32::from_le_bytes([
                raw[pos + 4],
                raw[pos + 5],
                raw[pos + 6],
                raw[pos + 7],
            ]) as usize;
            let payload_start = pos + 8;
            if payload_start > raw.len() {
                break;
            }
            let payload_end = payload_start.saturating_add(chunk_size).min(raw.len());
            if chunk_id == b"fmt " && payload_end - payload_start >= 16 {
                audio_format = u16::from_le_bytes([raw[payload_start], raw[payload_start + 1]]);
                channels = u16::from_le_bytes([raw[payload_start + 2], raw[payload_start + 3]]);
                sample_rate = u32::from_le_bytes([
                    raw[payload_start + 4],
                    raw[payload_start + 5],
                    raw[payload_start + 6],
                    raw[payload_start + 7],
                ]);
                bits_per_sample = u16::from_le_bytes([raw[payload_start + 14], raw[payload_start + 15]]);
            } else if chunk_id == b"data" {
                data_slice = Some(&raw[payload_start..payload_end]);
                break;
            }
            pos = payload_start
                .saturating_add(chunk_size)
                .saturating_add(chunk_size & 1);
        }

        if audio_format != 1 {
            return Err(format!("Unsupported WAV audioFormat={audio_format}"));
        }
        let pcm = data_slice.ok_or_else(|| "WAV payload missing data chunk".to_string())?;
        if pcm.len() < 2 {
            return Err("WAV data chunk is empty".to_string());
        }
        return Ok(pcm_to_wav_with_params(
            pcm,
            sample_rate.clamp(8_000, 48_000),
            channels,
            bits_per_sample,
        ));
    }

    let rate = parse_mime_u32(mime, "rate").unwrap_or(24_000).clamp(8_000, 48_000);
    let channels = parse_mime_u32(mime, "channels").unwrap_or(1).clamp(1, 2) as u16;
    if raw.len() < 2 {
        return Err("Empty PCM audio payload".to_string());
    }
    Ok(pcm_to_wav_with_params(raw, rate, channels, 16))
}

/// Ensures streamed 16-bit PCM frames stay even-byte aligned across arbitrary chunk boundaries.
pub fn align_pcm16_chunk(raw: &[u8], carry: &mut Option<u8>) -> Vec<u8> {
    let total = raw.len() + usize::from(carry.is_some());
    if total < 2 {
        if let Some(&b) = raw.first() {
            *carry = Some(b);
        }
        return Vec::new();
    }
    let even = total & !1usize;
    let mut out = Vec::with_capacity(even);
    if let Some(prev) = carry.take() {
        out.push(prev);
    }
    let take = even - out.len();
    out.extend_from_slice(&raw[..take]);
    if take < raw.len() {
        *carry = Some(raw[take]);
    }
    out
}

/// POST /api/voice/preview — generates and caches a short WAV audio preview for an official voice.
pub async fn preview(State(app): State<AppState>, Json(req): Json<PreviewRequest>) -> crate::Res {
    let Some(voice) = OFFICIAL_VOICES
        .iter()
        .find(|v| v.id.eq_ignore_ascii_case(req.voice_name.trim()))
    else {
        return Err(http::bad("Unknown Gemini voice name"));
    };
    let sample_text = req
        .text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(180).collect::<String>())
        .unwrap_or_else(|| {
            format!(
                "Hi, I am {} — ready to help you in real time with a {} tone.",
                voice.name,
                voice.tone.to_lowercase()
            )
        });
    let style = req.style.as_deref().map(str::trim).unwrap_or("");
    let prompt = if style.is_empty() {
        format!("Say naturally: {sample_text}")
    } else {
        format!("Speak in this style ({style}): {sample_text}")
    };

    let mut hasher = Sha256::new();
    hasher.update(b"v2:");
    hasher.update(voice.id.as_bytes());
    hasher.update(b"|");
    hasher.update(prompt.as_bytes());
    let cache_key = format!("{:x}", hasher.finalize());

    if let Some((model, wav)) = preview_mem_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&cache_key)
        .cloned()
    {
        return Ok(Json(json!({
            "voice_name": voice.id,
            "mime_type": "audio/wav",
            "audio_base64": B64.encode(&wav),
            "model": model,
            "cached": true,
        })));
    }

    let cache_dir = app.cfg.data_dir.join("voice_previews");
    let cache_path = cache_dir.join(format!("{cache_key}.wav"));
    if let Ok(wav) = std::fs::read(&cache_path)
        && wav.len() > 44
    {
        preview_mem_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(cache_key.clone(), ("cached".into(), wav.clone()));
        return Ok(Json(json!({
            "voice_name": voice.id,
            "mime_type": "audio/wav",
            "audio_base64": B64.encode(&wav),
            "model": "cached",
            "cached": true,
        })));
    }

    let Some(key) = integrations::gemini_api_key(&app.cfg.data_dir) else {
        return Err(http::ApiError(
            StatusCode::PRECONDITION_FAILED,
            "Add your Gemini API key in Settings -> APIs to preview voices.".into(),
        ));
    };

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| http::bad(e.to_string()))?;

    let payload = json!({
        "contents": [{ "parts": [{ "text": prompt }] }],
        "generationConfig": {
            "responseModalities": ["AUDIO"],
            "speechConfig": {
                "voiceConfig": {
                    "prebuiltVoiceConfig": {
                        "voiceName": voice.id
                    }
                }
            }
        }
    });

    let mut last_err = String::from("Voice preview failed");
    for model in PREVIEW_TTS_MODELS {
        let url = format!("{GEMINI_REST_BASE}/{model}:generateContent");
        let resp = match client
            .post(&url)
            .header("x-goog-api-key", &key)
            .json(&payload)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                last_err = format!("{model}: {e}");
                continue;
            }
        };
        let status = resp.status();
        let body: Value = match resp.json().await {
            Ok(v) => v,
            Err(e) => {
                last_err = format!("{model} HTTP {status}: {e}");
                continue;
            }
        };
        if !status.is_success() {
            let msg = body["error"]["message"].as_str().unwrap_or("request failed");
            last_err = format!("{model} HTTP {status}: {msg}");
            continue;
        }
        let inline = &body["candidates"][0]["content"]["parts"][0]["inlineData"];
        if let Some(b64) = inline["data"].as_str()
            && let Ok(raw) = B64.decode(b64)
            && !raw.is_empty()
        {
            let mime = inline["mimeType"].as_str().unwrap_or("audio/L16;rate=24000");
            let wav = match normalize_audio_to_wav(&raw, mime) {
                Ok(w) => w,
                Err(e) => {
                    last_err = format!("{model}: {e}");
                    continue;
                }
            };
            let _ = std::fs::create_dir_all(&cache_dir);
            let _ = std::fs::write(&cache_path, &wav);
            {
                let mut mem = preview_mem_cache().lock().unwrap_or_else(|e| e.into_inner());
                if mem.len() > 64 {
                    mem.clear();
                }
                mem.insert(cache_key, ((*model).to_string(), wav.clone()));
            }
            return Ok(Json(json!({
                "voice_name": voice.id,
                "mime_type": "audio/wav",
                "audio_base64": B64.encode(&wav),
                "model": model,
                "cached": false,
            })));
        }
        last_err = format!("{model} returned no audio payload");
    }

    Err(http::ApiError(StatusCode::BAD_GATEWAY, last_err))
}

#[derive(Deserialize)]
pub struct CallQuery {
    pub bot_id: String,
}

/// Builds the Gemini Live BidiGenerateContent setup frame with voice config, personality,
/// transcription enabled, and live tools (present_visual, get_recent_work, send_to_bot).
pub fn call_setup_message(
    model: &str,
    bot_name: &str,
    role_excerpt: &str,
    settings: &BotVoiceSettings,
    recap: Option<&str>,
) -> Value {
    let model_path = if model.starts_with("models/") {
        model.to_string()
    } else {
        format!("models/{model}")
    };
    let mut sys = format!(
        "You are {bot_name} on a live real-time voice call with the owner. \
         Speak naturally, concisely, and warmly in the same language the owner speaks (Roman Urdu / Urdu / Hindi / English). \
         Keep spoken replies crisp and conversational. \
         Whenever you mention a published article, report, image, file, link, or structured result, \
         call get_recent_work if needed and call present_visual so it appears live below your call screen."
    );
    if !settings.voice_style.is_empty() {
        sys.push_str("\nVoice personality & style: ");
        sys.push_str(&settings.voice_style);
    }
    if !role_excerpt.is_empty() {
        sys.push_str("\nBot role summary:\n");
        sys.push_str(role_excerpt);
    }
    if let Some(summary) = recap
        && !summary.is_empty()
    {
        sys.push_str("\nOngoing call context (seamless model handoff — continue naturally without re-greeting):\n");
        sys.push_str(summary);
    }

    let tools = json!([{
        "functionDeclarations": [
            {
                "name": "present_visual",
                "description": "Display an inline visual card, published article, image, file, or link live below the voice call screen while speaking.",
                "parameters": {
                    "type": "OBJECT",
                    "properties": {
                        "kind": { "type": "STRING", "description": "One of: article, image, file, card, link" },
                        "title": { "type": "STRING", "description": "Short clear title" },
                        "subtitle": { "type": "STRING", "description": "Optional subtitle or status" },
                        "content": { "type": "STRING", "description": "Markdown or text excerpt for articles/cards" },
                        "url": { "type": "STRING", "description": "Optional URL or /api/bots/... file URL" },
                        "mimeType": { "type": "STRING", "description": "Optional MIME type e.g. image/png" }
                    },
                    "required": ["kind", "title"]
                }
            },
            {
                "name": "get_recent_work",
                "description": "Look up this bot's recent chat replies, published reports/articles, and recent output files or images so you can answer accurately and show them on screen.",
                "parameters": {
                    "type": "OBJECT",
                    "properties": {
                        "query": { "type": "STRING", "description": "Optional keyword to filter recent work, articles, images, or files" }
                    }
                }
            },
            {
                "name": "send_to_bot",
                "description": "Queue a background task or instruction for the bot to execute immediately while staying on the call.",
                "parameters": {
                    "type": "OBJECT",
                    "properties": {
                        "instruction": { "type": "STRING", "description": "The exact task for the bot to perform" }
                    },
                    "required": ["instruction"]
                }
            },
            {
                "name": "desktop_control",
                "description": "Control the user's paired macOS or Windows computer (open/focus/quit apps, read/write/delete/list files, capture screen, mouse/keyboard, shell commands) strictly according to their Computer Control permissions.",
                "parameters": {
                    "type": "OBJECT",
                    "properties": {
                        "action": { "type": "STRING", "description": "Action name: file_read, file_write, file_delete, file_move, file_list, file_search, app_open, app_focus, app_quit, app_list_running, screen_capture, mouse_click, keyboard_type, keyboard_hotkey, shell_exec" },
                        "params_json": { "type": "STRING", "description": "JSON object of action parameters, e.g. {\"app\":\"Safari\"} or {\"path\":\"/Users/me/notes.txt\"}" }
                    },
                    "required": ["action"]
                }
            }
        ]
    }]);

    let mut gen_cfg = json!({
        "responseModalities": ["AUDIO"],
        "speechConfig": {
            "voiceConfig": {
                "prebuiltVoiceConfig": {
                    "voiceName": settings.voice_name
                }
            }
        }
    });

    let clean_id = model.trim_start_matches("models/");
    let supports_thinking = DEFAULT_LIVE_MODELS
        .iter()
        .find(|m| m.id == clean_id)
        .is_some_and(|m| m.supports_thinking);
    if supports_thinking {
        let level = if clean_id.contains("extended-thinking") { "low" } else { "minimal" };
        gen_cfg["thinkingConfig"] = json!({ "thinkingLevel": level });
    }

    json!({
        "setup": {
            "model": model_path,
            "generationConfig": gen_cfg,
            "systemInstruction": { "parts": [{ "text": sys }] },
            "inputAudioTranscription": {},
            "outputAudioTranscription": {},
            "tools": tools,
        }
    })
}

/// Normalizes a visual artifact event payload sent to clients over the live call WebSocket.
pub fn make_visual_event(
    kind: &str,
    title: &str,
    subtitle: &str,
    content: &str,
    url: &str,
    mime_type: &str,
    meta: Value,
) -> Value {
    let clean_kind = match kind.trim().to_lowercase().as_str() {
        "article" | "image" | "file" | "card" | "link" => kind.trim().to_lowercase(),
        _ => "card".to_string(),
    };
    json!({
        "type": "visual",
        "id": format!("vis-{}", crate::short_id()),
        "kind": clean_kind,
        "title": title.trim(),
        "subtitle": subtitle.trim(),
        "content": content,
        "url": url.trim(),
        "mimeType": mime_type.trim(),
        "meta": meta,
    })
}

/// GET /api/voice/call?bot_id={id} — Full-duplex bidirectional Gemini Live WebSocket call.
pub async fn handle_call(
    State(app): State<AppState>,
    Query(query): Query<CallQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if let Err(err) = owner_request(&headers) {
        return err.into_response();
    }
    if owner_auth::enabled() && !owner_auth::authorized(&headers, true) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "Login required"})),
        )
            .into_response();
    }
    if app.db.bot(&query.bot_id).is_none() {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "Bot not found"})),
        )
            .into_response();
    }
    let key = integrations::gemini_api_key(&app.cfg.data_dir);
    let mut response = ws.on_upgrade(move |socket| run_call_session(app, socket, query.bot_id, key));
    if let Some(cookie) = owner_auth::renewal(&headers).and_then(|c| c.parse().ok()) {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
    response
}

type UpstreamWs = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
>;

fn bidi_endpoint() -> String {
    std::env::var("ZEV_GEMINI_LIVE_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| BIDI_ENDPOINT.to_string())
}

async fn open_upstream(key: &str, setup: &Value) -> Result<UpstreamWs, String> {
    let mut req = bidi_endpoint()
        .into_client_request()
        .map_err(|e| e.to_string())?;
    let val = HeaderValue::from_str(key)
        .map_err(|_| "Gemini API key contains invalid header characters".to_string())?;
    req.headers_mut().insert("x-goog-api-key", val);

    let (mut ws, _) = tokio::time::timeout(
        Duration::from_secs(12),
        tokio_tungstenite::connect_async(req),
    )
    .await
    .map_err(|_| "Gemini Live connection timed out".to_string())?
    .map_err(|e| match e {
        tungstenite::Error::Http(r) => format!("Gemini Live HTTP {}", r.status()),
        other => format!("Gemini Live connection error: {other}"),
    })?;

    ws.send(tungstenite::Message::Text(setup.to_string().into()))
        .await
        .map_err(|e| format!("Failed sending Gemini Live setup: {e}"))?;

    let wait_ready = async {
        while let Some(msg) = ws.next().await {
            let v = match msg {
                Ok(tungstenite::Message::Text(t)) => serde_json::from_str::<Value>(&t).ok(),
                Ok(tungstenite::Message::Binary(b)) => serde_json::from_slice::<Value>(&b).ok(),
                Ok(tungstenite::Message::Close(f)) => {
                    let why = f.map(|x| x.reason.to_string()).unwrap_or_default();
                    return Err(if why.is_empty() {
                        "Gemini Live closed the session during setup".to_string()
                    } else {
                        format!("Gemini Live closed: {why}")
                    });
                }
                Ok(_) => None,
                Err(e) => return Err(format!("Gemini Live stream error: {e}")),
            };
            if let Some(v) = v {
                if v.get("setupComplete").is_some() {
                    return Ok(());
                }
                if let Some(m) = v["error"]["message"].as_str() {
                    return Err(format!("Gemini Live: {m}"));
                }
            }
        }
        Err("Gemini Live closed the session before setupComplete".to_string())
    };

    tokio::time::timeout(Duration::from_secs(12), wait_ready)
        .await
        .map_err(|_| "Gemini Live did not finish setup in time".to_string())??;

    Ok(ws)
}

async fn send_json(socket: &mut WebSocket, val: &Value) -> bool {
    socket.send(Message::Text(val.to_string().into())).await.is_ok()
}

fn bot_role_excerpt(app: &AppState, bot_id: &str) -> String {
    std::fs::read_to_string(app.bot_dir(bot_id).join("ROLE.md"))
        .unwrap_or_default()
        .chars()
        .take(1200)
        .collect()
}

/// Executes a live-call tool invocation and returns (tool_response_value, visual_events).
async fn execute_call_tool(app: &AppState, bot_id: &str, name: &str, args: &Value) -> (Value, Vec<Value>) {
    match name {
        "present_visual" => {
            let vis = make_visual_event(
                args["kind"].as_str().unwrap_or("card"),
                args["title"].as_str().unwrap_or("Update"),
                args["subtitle"].as_str().unwrap_or(""),
                args["content"].as_str().unwrap_or(""),
                args["url"].as_str().unwrap_or(""),
                args["mimeType"].as_str().unwrap_or(""),
                json!({ "source": "live_call" }),
            );
            (json!({ "shown": true, "id": vis["id"] }), vec![vis])
        }
        "get_recent_work" => {
            let q = args["query"].as_str().unwrap_or("").trim().to_lowercase();
            let mut visuals = Vec::new();
            let mut summary_items = Vec::new();

            let msgs = app.db.messages(bot_id, 12);
            for m in msgs.iter().rev().take(12) {
                if m.role == "plan" || m.text.trim().is_empty() {
                    continue;
                }
                if !q.is_empty() && !m.text.to_lowercase().contains(&q) {
                    continue;
                }
                summary_items.push(json!({
                    "type": "message",
                    "role": m.role,
                    "excerpt": m.text.chars().take(360).collect::<String>(),
                }));
                if summary_items.len() >= 5 {
                    break;
                }
            }

            let out_dir = app.bot_dir(bot_id).join("outputs");
            if let Ok(entries) = std::fs::read_dir(&out_dir) {
                let mut files: Vec<(String, std::time::SystemTime, u64)> = entries
                    .flatten()
                    .filter_map(|e| {
                        let meta = e.metadata().ok()?;
                        if !meta.is_file() {
                            return None;
                        }
                        let fname = e.file_name().to_string_lossy().to_string();
                        Some((fname, meta.modified().unwrap_or(std::time::UNIX_EPOCH), meta.len()))
                    })
                    .collect();
                files.sort_by(|a, b| b.1.cmp(&a.1));
                for (fname, _, size) in files.into_iter().take(6) {
                    if !q.is_empty() && !fname.to_lowercase().contains(&q) {
                        continue;
                    }
                    let lower = fname.to_lowercase();
                    let is_img = lower.ends_with(".png")
                        || lower.ends_with(".jpg")
                        || lower.ends_with(".jpeg")
                        || lower.ends_with(".webp")
                        || lower.ends_with(".gif");
                    let is_article = lower.ends_with(".md") || lower.ends_with(".html") || lower.ends_with(".txt");
                    let url = format!("/api/bots/{bot_id}/files/out/{fname}");
                    summary_items.push(json!({
                        "type": if is_img { "image" } else if is_article { "article" } else { "file" },
                        "name": fname,
                        "url": url,
                        "bytes": size,
                    }));
                    if visuals.len() < 3 {
                        if is_img {
                            let mime = if lower.ends_with(".png") { "image/png" } else if lower.ends_with(".webp") { "image/webp" } else { "image/jpeg" };
                            visuals.push(make_visual_event(
                                "image",
                                &fname,
                                "Workspace output image",
                                "",
                                &url,
                                mime,
                                json!({ "bytes": size }),
                            ));
                        } else if is_article {
                            let excerpt: String = std::fs::read_to_string(out_dir.join(&fname))
                                .unwrap_or_default()
                                .chars()
                                .take(2400)
                                .collect();
                            visuals.push(make_visual_event(
                                "article",
                                &fname,
                                "Workspace document",
                                &excerpt,
                                &url,
                                "text/markdown",
                                json!({ "bytes": size }),
                            ));
                        } else {
                            visuals.push(make_visual_event(
                                "file",
                                &fname,
                                &format!("{size} bytes"),
                                "",
                                &url,
                                "application/octet-stream",
                                json!({ "bytes": size }),
                            ));
                        }
                    }
                }
            }

            (json!({ "items": summary_items, "visualsShown": visuals.len() }), visuals)
        }
        "send_to_bot" => {
            let instruction = args["instruction"].as_str().unwrap_or("").trim();
            if instruction.is_empty() {
                return (json!({ "queued": false, "error": "empty instruction" }), vec![]);
            }
            let msg = app.db.add_message(bot_id, "user", instruction, None, false, None);
            app.push_message(&msg);
            app.enqueue(msg);
            let vis = make_visual_event(
                "card",
                "Task sent to bot",
                "Running in background",
                instruction,
                "",
                "",
                json!({ "botId": bot_id }),
            );
            (json!({ "queued": true }), vec![vis])
        }
        _ => (json!({ "error": format!("Unknown tool: {name}") }), vec![]),
    }
}

async fn run_call_session(app: AppState, mut socket: WebSocket, bot_id: String, key: Option<String>) {
    let Some(key) = key else {
        let _ = send_json(
            &mut socket,
            &json!({
                "type": "error",
                "code": "no_gemini_key",
                "message": "Add your Gemini API key in Settings -> APIs to start live voice calls."
            }),
        )
        .await;
        return;
    };

    let Some(bot) = app.db.bot(&bot_id) else {
        let _ = send_json(&mut socket, &json!({"type": "error", "code": "not_found", "message": "Bot not found"})).await;
        return;
    };

    let settings = get_bot_voice(&app.db, &bot_id);
    let chain = effective_fallback_chain(&settings);
    let role_excerpt = bot_role_excerpt(&app, &bot_id);

    let _ = send_json(
        &mut socket,
        &json!({ "type": "state", "state": "connecting", "model": chain.first().cloned().unwrap_or_default() }),
    )
    .await;

    let mut model_idx = 0usize;
    let mut recap_lines: Vec<String> = Vec::new();
    let mut upstream: Option<UpstreamWs> = None;
    let mut active_model = String::new();

    while model_idx < chain.len() {
        let candidate = &chain[model_idx];
        let setup = call_setup_message(candidate, &bot.name, &role_excerpt, &settings, None);
        match open_upstream(&key, &setup).await {
            Ok(ws) => {
                active_model = candidate.clone();
                upstream = Some(ws);
                break;
            }
            Err(e) => {
                if should_failover_error(&e) && model_idx + 1 < chain.len() {
                    model_idx += 1;
                    let _ = send_json(
                        &mut socket,
                        &json!({
                            "type": "state",
                            "state": "switching_model",
                            "model": chain[model_idx],
                            "reason": "connect_failover",
                        }),
                    )
                    .await;
                    continue;
                }
                let _ = send_json(&mut socket, &json!({"type": "error", "code": "connect_failed", "message": e})).await;
                return;
            }
        }
    }

    let Some(mut up) = upstream else {
        let _ = send_json(&mut socket, &json!({"type": "error", "code": "all_models_failed", "message": "All Gemini Live models are currently unavailable."})).await;
        return;
    };

    if !send_json(
        &mut socket,
        &json!({
            "type": "ready",
            "bot_id": bot_id,
            "model": active_model,
            "voice_name": settings.voice_name,
            "fallback_chain": chain,
        }),
    )
    .await
    {
        return;
    }
    let _ = send_json(&mut socket, &json!({ "type": "state", "state": "listening", "model": active_model })).await;

    let mut window_started = Instant::now();
    let mut est_tokens_in_window: u64 = 0;
        let mut is_speaking = false;
        let mut pcm_out_carry: Option<u8> = None;
    const PROACTIVE_TPM_THRESHOLD: u64 = 58_000;
    let mut failovers_used: usize = 0;

    loop {
        if window_started.elapsed() >= Duration::from_secs(60) {
            window_started = Instant::now();
            est_tokens_in_window = 0;
        }

        let mut need_failover: Option<&str> = if est_tokens_in_window >= PROACTIVE_TPM_THRESHOLD
            && failovers_used < chain.len().saturating_sub(1)
        {
            Some("tpm_threshold")
        } else {
            None
        };

        if need_failover.is_none() {
            tokio::select! {
                client_msg = socket.recv() => {
                    match client_msg {
                        Some(Ok(Message::Binary(pcm))) => {
                            if !pcm.is_empty() {
                                est_tokens_in_window += ((pcm.len() as u64) / 1000).max(1);
                                let frame = json!({
                                    "realtimeInput": {
                                        "audio": {
                                            "mimeType": "audio/pcm;rate=16000",
                                            "data": B64.encode(&pcm)
                                        }
                                    }
                                });
                                if up.send(tungstenite::Message::Text(frame.to_string().into())).await.is_err() {
                                    need_failover = Some("upstream_send_failed");
                                }
                            }
                        }
                        Some(Ok(Message::Text(txt))) => {
                            let parsed: Value = serde_json::from_str(&txt).unwrap_or_default();
                            match parsed["type"].as_str().unwrap_or("") {
                                "end" => {
                                    let _ = send_json(&mut socket, &json!({ "type": "state", "state": "ended" })).await;
                                    break;
                                }
                                "audio_end" => {
                                    let _ = up.send(tungstenite::Message::Text(
                                        json!({ "realtimeInput": { "audioStreamEnd": true } }).to_string().into()
                                    )).await;
                                }
                                "interrupt" => {
                                    let _ = send_json(&mut socket, &json!({ "type": "interrupted" })).await;
                                    let _ = send_json(&mut socket, &json!({ "type": "state", "state": "listening", "model": active_model })).await;
                                }
                                "text" => {
                                    if let Some(t) = parsed["text"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                                        recap_lines.push(format!("User: {t}"));
                                        if recap_lines.len() > 12 {
                                            recap_lines.remove(0);
                                        }
                                        est_tokens_in_window += (t.len() as u64 / 4).max(4);
                                        let frame = json!({
                                            "clientContent": {
                                                "turns": [{ "role": "user", "parts": [{ "text": t }] }],
                                                "turnComplete": true
                                            }
                                        });
                                        if up.send(tungstenite::Message::Text(frame.to_string().into())).await.is_err() {
                                            need_failover = Some("upstream_send_failed");
                                        } else {
                                            let _ = send_json(&mut socket, &json!({ "type": "state", "state": "thinking", "model": active_model })).await;
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                        Some(Ok(Message::Close(_))) | None => break,
                        Some(Err(_)) => break,
                        _ => {}
                    }
                }
                up_msg = up.next() => {
                    let parsed_frame: Result<Option<Value>, Option<String>> = match up_msg {
                        Some(Ok(tungstenite::Message::Text(t))) => Ok(serde_json::from_str::<Value>(&t).ok()),
                        Some(Ok(tungstenite::Message::Binary(b))) => Ok(serde_json::from_slice::<Value>(&b).ok()),
                        Some(Ok(tungstenite::Message::Close(frame))) => {
                            let why = frame.map(|f| f.reason.to_string()).unwrap_or_default();
                            Err(Some(why))
                        }
                        Some(Err(_)) | None => Err(None),
                        _ => Ok(None),
                    };
                    match parsed_frame {
                        Ok(Some(v)) => {
                                if let Some(err_msg) = v["error"]["message"].as_str() {
                                    if should_failover_error(err_msg) {
                                        need_failover = Some("quota_or_error");
                                    } else {
                                        let _ = send_json(&mut socket, &json!({ "type": "error", "code": "upstream_error", "message": err_msg })).await;
                                    }
                                } else {
                                if let Some(toks) = v["usageMetadata"]["totalTokenCount"].as_u64() {
                                    est_tokens_in_window = est_tokens_in_window.max(toks);
                                }
                                if let Some(calls) = v["toolCall"]["functionCalls"].as_array() {
                                    let _ = send_json(&mut socket, &json!({ "type": "state", "state": "thinking", "model": active_model })).await;
                                    let mut responses = Vec::new();
                                    for c in calls {
                                        let call_id = c["id"].as_str().unwrap_or("");
                                        let name = c["name"].as_str().unwrap_or("");
                                        let args = &c["args"];
                                        let (resp_val, visuals) = execute_call_tool(&app, &bot_id, name, args).await;
                                        for vis in visuals {
                                            let _ = send_json(&mut socket, &vis).await;
                                        }
                                        responses.push(json!({
                                            "id": call_id,
                                            "name": name,
                                            "response": resp_val,
                                        }));
                                    }
                                    let tool_reply = json!({
                                        "toolResponse": { "functionResponses": responses }
                                    });
                                    let _ = up.send(tungstenite::Message::Text(tool_reply.to_string().into())).await;
                                }
                                if let Some(sc) = v.get("serverContent") {
                                    if sc["interrupted"].as_bool() == Some(true) {
                                        is_speaking = false;
                                        pcm_out_carry = None;
                                        let _ = send_json(&mut socket, &json!({ "type": "interrupted" })).await;
                                        let _ = send_json(&mut socket, &json!({ "type": "state", "state": "listening", "model": active_model })).await;
                                    }
                                    if let Some(in_tr) = sc["inputTranscription"]["text"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                                        let is_final = sc["inputTranscription"]["finished"].as_bool().unwrap_or(false);
                                        if is_final {
                                            recap_lines.push(format!("User: {in_tr}"));
                                            if recap_lines.len() > 12 { recap_lines.remove(0); }
                                        }
                                        let _ = send_json(&mut socket, &json!({
                                            "type": "transcript",
                                            "role": "user",
                                            "text": in_tr,
                                            "final": is_final,
                                        })).await;
                                    }
                                    if let Some(out_tr) = sc["outputTranscription"]["text"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                                        let is_final = sc["outputTranscription"]["finished"].as_bool().unwrap_or(false);
                                        if is_final {
                                            recap_lines.push(format!("{}: {out_tr}", bot.name));
                                            if recap_lines.len() > 12 { recap_lines.remove(0); }
                                        }
                                        let _ = send_json(&mut socket, &json!({
                                            "type": "transcript",
                                            "role": "assistant",
                                            "text": out_tr,
                                            "final": is_final,
                                        })).await;
                                    }
                                    if let Some(parts) = sc["modelTurn"]["parts"].as_array() {
                                        for part in parts {
                                            if let Some(b64) = part["inlineData"]["data"].as_str()
                                                && let Ok(pcm_raw) = B64.decode(b64)
                                                && !pcm_raw.is_empty()
                                            {
                                                let pcm_out = align_pcm16_chunk(&pcm_raw, &mut pcm_out_carry);
                                                if !pcm_out.is_empty() {
                                                    est_tokens_in_window += ((pcm_out.len() as u64) / 1500).max(1);
                                                    if !is_speaking {
                                                        is_speaking = true;
                                                        let _ = send_json(&mut socket, &json!({ "type": "state", "state": "speaking", "model": active_model })).await;
                                                    }
                                                    if socket.send(Message::Binary(pcm_out.into())).await.is_err() {
                                                        return;
                                                    }
                                                }
                                            }
                                            if part["thought"].as_bool() != Some(true)
                                                && let Some(text) = part["text"].as_str().map(str::trim).filter(|s| !s.is_empty())
                                            {
                                                let _ = send_json(&mut socket, &json!({
                                                    "type": "transcript",
                                                    "role": "assistant",
                                                    "text": text,
                                                    "final": false,
                                                })).await;
                                            }
                                        }
                                    }
                                    if sc["turnComplete"].as_bool() == Some(true) {
                                        is_speaking = false;
                                        pcm_out_carry = None;
                                        let _ = send_json(&mut socket, &json!({ "type": "turn_complete", "model": active_model })).await;
                                        let _ = send_json(&mut socket, &json!({ "type": "state", "state": "listening", "model": active_model })).await;
                                    }
                                }
                                }
                            }
                        Ok(None) => {}
                        Err(Some(why)) => {
                            if why.is_empty() || should_failover_error(&why) {
                                need_failover = Some("upstream_closed");
                            } else {
                                let _ = send_json(&mut socket, &json!({ "type": "error", "code": "upstream_closed", "message": why })).await;
                                break;
                            }
                        }
                        Err(None) => {
                            need_failover = Some("upstream_disconnected");
                        }
                    }
                }
            }
        }

        if let Some(reason) = need_failover {
            let mut switched = false;
            let recap = if recap_lines.is_empty() {
                None
            } else {
                Some(recap_lines.join("\n"))
            };
            while failovers_used < chain.len() {
                model_idx = (model_idx + 1) % chain.len();
                failovers_used += 1;
                let next_model = &chain[model_idx];
                let _ = send_json(
                    &mut socket,
                    &json!({
                        "type": "state",
                        "state": "switching_model",
                        "model": next_model,
                        "reason": reason,
                    }),
                )
                .await;
                let setup = call_setup_message(
                    next_model,
                    &bot.name,
                    &role_excerpt,
                    &settings,
                    recap.as_deref(),
                );
                if let Ok(new_ws) = open_upstream(&key, &setup).await {
                    up = new_ws;
                    active_model = next_model.clone();
                    window_started = Instant::now();
                    est_tokens_in_window = 0;
                    switched = true;
                    let _ = send_json(
                        &mut socket,
                        &json!({ "type": "state", "state": "listening", "model": active_model }),
                    )
                    .await;
                    break;
                }
            }
            if !switched {
                let _ = send_json(
                    &mut socket,
                    &json!({
                        "type": "error",
                        "code": "failover_exhausted",
                        "message": "All Gemini Live fallback models hit limits or disconnected."
                    }),
                )
                .await;
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_fallback_chain_puts_latest_first_and_legacy_25_strictly_last() {
        let chain = effective_fallback_chain(&BotVoiceSettings::default());
        assert_eq!(chain.first().map(String::as_str), Some("gemini-live-1"));
        assert_eq!(chain.get(1).map(String::as_str), Some("gemini-4-live"));
        assert_eq!(
            chain.last().map(String::as_str),
            Some("gemini-2.5-flash-native-audio-preview-12-2025")
        );
        assert!(chain.len() >= 6);
    }

    #[test]
    fn custom_bot_live_models_override_takes_priority_without_duplicates() {
        let s = BotVoiceSettings {
            live_models: vec!["gemini-4-live".into(), "models/gemini-live-1".into()],
            ..Default::default()
        };
        let chain = effective_fallback_chain(&s);
        assert_eq!(chain[0], "gemini-4-live");
        assert_eq!(chain[1], "gemini-live-1");
        let unique: std::collections::HashSet<&String> = chain.iter().collect();
        assert_eq!(unique.len(), chain.len());
    }

    #[test]
    fn failover_triggers_on_429_tpm_and_resource_exhausted() {
        assert!(should_failover_error("Gemini Live HTTP 429 Too Many Requests"));
        assert!(should_failover_error("RESOURCE_EXHAUSTED: tokens per minute exceeded"));
        assert!(should_failover_error("Quota exceeded for model"));
        assert!(!should_failover_error("Invalid JSON syntax in client message"));
    }

    #[test]
    fn bot_voice_settings_deserialize_backward_compatibly_with_defaults() {
        let empty: BotVoiceSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, BotVoiceSettings::default());
        assert_eq!(empty.voice_name, "Aoede");
        assert_eq!(empty.voice_gender, "female");

        let partial: BotVoiceSettings = serde_json::from_str(r#"{"voice_name":"Puck","voice_style":"Crisp & upbeat"}"#).unwrap();
        let clean = partial.sanitized();
        assert_eq!(clean.voice_name, "Puck");
        assert_eq!(clean.voice_style, "Crisp & upbeat");

        let bad: BotVoiceSettings = serde_json::from_str(r#"{"voice_name":"NonExistentVoice"}"#).unwrap();
        assert_eq!(bad.sanitized().voice_name, "Aoede");
    }

    #[test]
    fn normalize_audio_to_wav_strips_trailing_riff_chunks_and_wraps_raw_pcm() {
        let pcm = vec![0x10u8, 0x00, 0x20, 0x00, 0x30, 0x00, 0x40, 0x00];
        let mut wav_with_trailing = pcm_to_wav(&pcm, 24_000);
        wav_with_trailing.extend_from_slice(b"LIST");
        wav_with_trailing.extend_from_slice(&4u32.to_le_bytes());
        wav_with_trailing.extend_from_slice(b"INFO");

        let clean = normalize_audio_to_wav(&wav_with_trailing, "audio/wav").unwrap();
        assert_eq!(clean.len(), 44 + pcm.len());
        assert_eq!(&clean[44..], &pcm[..]);

        let raw_odd = vec![1u8, 2, 3, 4, 5];
        let wrapped = normalize_audio_to_wav(&raw_odd, "audio/l16; rate=16000; channels=1").unwrap();
        assert_eq!(wrapped.len(), 44 + 4);
        let sr = u32::from_le_bytes([wrapped[24], wrapped[25], wrapped[26], wrapped[27]]);
        assert_eq!(sr, 16_000);
    }

    #[test]
    fn align_pcm16_chunk_preserves_sample_alignment_across_odd_splits() {
        let mut carry = None;
        let a = align_pcm16_chunk(&[1, 2, 3], &mut carry);
        assert_eq!(a, vec![1, 2]);
        assert_eq!(carry, Some(3));
        let b = align_pcm16_chunk(&[4, 5, 6], &mut carry);
        assert_eq!(b, vec![3, 4, 5, 6]);
        assert_eq!(carry, None);
    }

    #[test]
    fn pcm_to_wav_produces_valid_riff_header() {
        let pcm = vec![0u8; 480];
        let wav = pcm_to_wav(&pcm, 24_000);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(wav.len(), 44 + 480);
    }

    #[test]
    fn call_setup_message_includes_voice_and_visual_tools() {
        let settings = BotVoiceSettings {
            voice_name: "Charon".into(),
            voice_gender: "male".into(),
            voice_style: "Calm executive advisor".into(),
            live_models: vec![],
        };
        let msg = call_setup_message("gemini-live-1", "BizBot", "Helps run Bizlif", &settings, None);
        assert_eq!(msg["setup"]["model"], "models/gemini-live-1");
        assert_eq!(
            msg["setup"]["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]["voiceName"],
            "Charon"
        );
        let decls = msg["setup"]["tools"][0]["functionDeclarations"].as_array().unwrap();
        assert!(decls.iter().any(|d| d["name"] == "present_visual"));
        assert!(decls.iter().any(|d| d["name"] == "get_recent_work"));
        assert!(decls.iter().any(|d| d["name"] == "send_to_bot"));
    }
}
