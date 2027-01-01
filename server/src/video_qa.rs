//! First-class video inspection, QA persistence, and delivery gating.
//!
//! Bots cannot natively watch video (view_image only accepts still images). Running dozens of
//! manual ffmpeg shell commands wastes 20+ minutes and still misses stale files or 404 frames.
//! video_inspect runs ffprobe, ebur128 loudness, freezedetect, signalstats blank/washed
//! detection, generates high-res timestamped contact sheets (attaching the primary sheet straight
//! to the model vision context), cross-references voice_timings into a VO-phrase -> frame map,
//! and persists a SHA-256-keyed QA record enforced by the share delivery gate.

use crate::{AppState, db::{Bot, now}};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, SystemTime};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

/// Largest stdout or stderr kept from one ffmpeg/ffprobe call. The rest is drained
/// so the child cannot fill the pipe, and a runaway log cannot take down botd.
const MAX_FFMPEG_CAPTURE: usize = 2 * 1024 * 1024;

fn push_tail(buf: &mut Vec<u8>, chunk: &[u8], max: usize) {
    buf.extend_from_slice(chunk);
    if buf.len() > max {
        let drop = buf.len() - max;
        buf.drain(..drop);
    }
}

async fn read_tail(mut pipe: impl tokio::io::AsyncRead + Unpin, max: usize) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match pipe.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => push_tail(&mut kept, &buf[..n], max),
        }
    }
    kept
}

trait RunCapped {
    async fn run_capped(&mut self) -> std::io::Result<std::process::Output>;
}

impl RunCapped for Command {
    async fn run_capped(&mut self) -> std::io::Result<std::process::Output> {
        capped_output(self).await
    }
}

/// Like `Command::output`, but keeps only the last `MAX_FFMPEG_CAPTURE` bytes of each pipe.
pub async fn capped_output(cmd: &mut Command) -> std::io::Result<std::process::Output> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let mut child = cmd.spawn()?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_task = tokio::spawn(async move {
        match stdout {
            Some(p) => read_tail(p, MAX_FFMPEG_CAPTURE).await,
            None => Vec::new(),
        }
    });
    let err_task = tokio::spawn(async move {
        match stderr {
            Some(p) => read_tail(p, MAX_FFMPEG_CAPTURE).await,
            None => Vec::new(),
        }
    });
    let status = child.wait().await?;
    Ok(std::process::Output {
        status,
        stdout: out_task.await.unwrap_or_default(),
        stderr: err_task.await.unwrap_or_default(),
    })
}

pub const DEFAULT_TARGET_LUFS: f64 = -14.0;
pub const DEFAULT_STATIC_THRESHOLD_SEC: f64 = 2.0;
pub const FREEZE_NOISE_FLOOR: f64 = 0.0005;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AudioSpike {
    pub at_sec: u32,
    pub rms_db: f64,
    pub jump_db: f64,
    pub kind: String,
}

pub fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS video_qa (
            sha256 TEXT PRIMARY KEY,
            bot_id TEXT NOT NULL,
            source_path TEXT NOT NULL,
            passed INTEGER NOT NULL,
            duration_sec REAL NOT NULL,
            width INTEGER NOT NULL,
            height INTEGER NOT NULL,
            fps REAL NOT NULL,
            has_audio INTEGER NOT NULL,
            lufs REAL,
            true_peak REAL,
            defects_json TEXT NOT NULL,
            warnings_json TEXT NOT NULL,
            static_segments_json TEXT NOT NULL,
            blank_frames_json TEXT NOT NULL,
            contact_sheets_json TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS video_qa_bot ON video_qa(bot_id, created_at DESC);

        CREATE TABLE IF NOT EXISTS recording_meta (
            video_path TEXT PRIMARY KEY,
            bot_id TEXT NOT NULL,
            duration_sec REAL NOT NULL,
            has_errors INTEGER NOT NULL,
            errors_json TEXT NOT NULL,
            actions_json TEXT NOT NULL DEFAULT '[]',
            static_segments_json TEXT NOT NULL,
            blank_frames_json TEXT NOT NULL,
            preview_sheet TEXT,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS recording_meta_bot ON recording_meta(bot_id, created_at DESC);",
    )?;
    // Safe additive migration for existing databases created before actions_json existed.
    let _ = c.execute(
        "ALTER TABLE recording_meta ADD COLUMN actions_json TEXT NOT NULL DEFAULT '[]'",
        [],
    );
    // Advisories emitted by video_assemble, keyed by the assembled file's sha256, so a later
    // video_inspect of the same file still reports them.
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS video_assembly_advisories (
            sha256 TEXT PRIMARY KEY,
            bot_id TEXT NOT NULL,
            advisories_json TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );",
    )?;
    Ok(())
}

pub fn save_assembly_advisories(c: &Connection, sha256: &str, bot_id: &str, advisories: &[String]) {
    let _ = c.execute(
        "INSERT OR REPLACE INTO video_assembly_advisories (sha256, bot_id, advisories_json, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![sha256, bot_id, serde_json::to_string(advisories).unwrap_or_else(|_| "[]".into()), now()],
    );
}

pub fn load_assembly_advisories(c: &Connection, sha256: &str) -> Vec<String> {
    c.query_row(
        "SELECT advisories_json FROM video_assembly_advisories WHERE sha256 = ?1",
        params![sha256],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
    .unwrap_or_default()
}

pub fn is_video_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| matches!(e.to_ascii_lowercase().as_str(), "mp4" | "mov" | "webm" | "mkv"))
        .unwrap_or(false)
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("Cannot open video for hashing: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("Cannot read video for hashing: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoMeta {
    pub duration_sec: f64,
    pub size_bytes: u64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub video_codec: String,
    pub has_audio: bool,
    pub audio_codec: Option<String>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StaticSegment {
    pub start_sec: f64,
    pub end_sec: f64,
    pub duration_sec: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrameAnomaly {
    pub at_sec: f64,
    pub kind: String,
    pub yavg: f64,
    pub satavg: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QaRecord {
    pub sha256: String,
    pub bot_id: String,
    pub source_path: String,
    pub passed: bool,
    pub duration_sec: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_audio: bool,
    pub lufs: Option<f64>,
    pub true_peak: Option<f64>,
    pub critical_defects: Vec<String>,
    pub warnings: Vec<String>,
    pub static_segments: Vec<StaticSegment>,
    pub blank_frames: Vec<FrameAnomaly>,
    pub contact_sheets: Vec<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordingMetaRecord {
    pub video_path: String,
    pub bot_id: String,
    pub duration_sec: f64,
    pub has_errors: bool,
    pub errors: Vec<Value>,
    #[serde(default)]
    pub actions: Vec<Value>,
    pub static_segments: Vec<StaticSegment>,
    pub blank_frames: Vec<FrameAnomaly>,
    pub preview_sheet: Option<String>,
    pub created_at: i64,
}

impl RecordingMetaRecord {
    /// Timestamp (seconds) of the first visible UI action (excluding snapshot/screenshot/tabs/wait).
    pub fn first_action_sec(&self) -> Option<f64> {
        self.actions.iter().find_map(|a| {
            let op = a["operation"].as_str().unwrap_or("");
            if matches!(op, "snapshot" | "screenshot" | "tabs" | "wait" | "") {
                None
            } else {
                a["startedAtSec"].as_f64().or_else(|| a["atSec"].as_f64())
            }
        })
    }

    /// Returns (startedAtSec, endedAtSec) of the first keyboard/type action in this recording.
    pub fn first_typing_span(&self) -> Option<(f64, f64)> {
        self.actions.iter().find_map(|a| {
            let op = a["operation"].as_str().unwrap_or("");
            if matches!(op, "keyboard" | "type") {
                let end = a["atSec"].as_f64()?;
                let start = a["startedAtSec"].as_f64().unwrap_or((end - 0.5).max(0.0));
                Some((start, end))
            } else {
                None
            }
        })
    }

    /// Returns timestamp of the first Enter press or send click after `after_sec`.
    pub fn first_submit_after(&self, after_sec: f64) -> Option<f64> {
        self.actions.iter().find_map(|a| {
            let op = a["operation"].as_str().unwrap_or("");
            let at = a["startedAtSec"].as_f64().or_else(|| a["atSec"].as_f64())?;
            if at < after_sec {
                return None;
            }
            let sum = a["summary"].as_str().unwrap_or("").to_ascii_lowercase();
            if (op == "press" && sum.contains("enter")) || op == "click" {
                Some(at)
            } else {
                None
            }
        })
    }
}

pub fn save_recording_meta(c: &Connection, rec: &RecordingMetaRecord) -> Result<(), String> {
    c.execute(
        "INSERT OR REPLACE INTO recording_meta
            (video_path, bot_id, duration_sec, has_errors, errors_json, actions_json, static_segments_json, blank_frames_json, preview_sheet, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            rec.video_path,
            rec.bot_id,
            rec.duration_sec,
            if rec.has_errors { 1 } else { 0 },
            serde_json::to_string(&rec.errors).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&rec.actions).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&rec.static_segments).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&rec.blank_frames).unwrap_or_else(|_| "[]".into()),
            rec.preview_sheet,
            rec.created_at,
        ],
    )
    .map_err(|e| format!("Cannot save recording metadata: {e}"))?;
    Ok(())
}

pub fn load_recording_meta(c: &Connection, video_path: &str) -> Option<RecordingMetaRecord> {
    c.query_row(
        "SELECT video_path, bot_id, duration_sec, has_errors, errors_json, actions_json, static_segments_json, blank_frames_json, preview_sheet, created_at
         FROM recording_meta WHERE video_path = ?1",
        params![video_path],
        |r| {
            let errors_s: String = r.get(4)?;
            let actions_s: String = r.get(5)?;
            let static_s: String = r.get(6)?;
            let blank_s: String = r.get(7)?;
            Ok(RecordingMetaRecord {
                video_path: r.get(0)?,
                bot_id: r.get(1)?,
                duration_sec: r.get(2)?,
                has_errors: r.get::<_, i64>(3)? != 0,
                errors: serde_json::from_str(&errors_s).unwrap_or_default(),
                actions: serde_json::from_str(&actions_s).unwrap_or_default(),
                static_segments: serde_json::from_str(&static_s).unwrap_or_default(),
                blank_frames: serde_json::from_str(&blank_s).unwrap_or_default(),
                preview_sheet: r.get(8)?,
                created_at: r.get(9)?,
            })
        },
    )
    .optional()
    .ok()
    .flatten()
}

pub fn save_qa(c: &Connection, rec: &QaRecord) -> Result<(), String> {
    c.execute(
        "INSERT OR REPLACE INTO video_qa
            (sha256, bot_id, source_path, passed, duration_sec, width, height, fps, has_audio, lufs, true_peak,
             defects_json, warnings_json, static_segments_json, blank_frames_json, contact_sheets_json, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        params![
            rec.sha256,
            rec.bot_id,
            rec.source_path,
            if rec.passed { 1 } else { 0 },
            rec.duration_sec,
            rec.width as i64,
            rec.height as i64,
            rec.fps,
            if rec.has_audio { 1 } else { 0 },
            rec.lufs,
            rec.true_peak,
            serde_json::to_string(&rec.critical_defects).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&rec.warnings).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&rec.static_segments).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&rec.blank_frames).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&rec.contact_sheets).unwrap_or_else(|_| "[]".into()),
            rec.created_at,
        ],
    )
    .map_err(|e| format!("Cannot save video QA record: {e}"))?;
    Ok(())
}

pub fn load_qa(c: &Connection, sha256: &str) -> Option<QaRecord> {
    c.query_row(
        "SELECT sha256, bot_id, source_path, passed, duration_sec, width, height, fps, has_audio, lufs, true_peak,
                defects_json, warnings_json, static_segments_json, blank_frames_json, contact_sheets_json, created_at
         FROM video_qa WHERE sha256 = ?1",
        params![sha256],
        |r| {
            let defects_s: String = r.get(11)?;
            let warnings_s: String = r.get(12)?;
            let static_s: String = r.get(13)?;
            let blank_s: String = r.get(14)?;
            let sheets_s: String = r.get(15)?;
            Ok(QaRecord {
                sha256: r.get(0)?,
                bot_id: r.get(1)?,
                source_path: r.get(2)?,
                passed: r.get::<_, i64>(3)? != 0,
                duration_sec: r.get(4)?,
                width: r.get::<_, i64>(5)? as u32,
                height: r.get::<_, i64>(6)? as u32,
                fps: r.get(7)?,
                has_audio: r.get::<_, i64>(8)? != 0,
                lufs: r.get(9)?,
                true_peak: r.get(10)?,
                critical_defects: serde_json::from_str(&defects_s).unwrap_or_default(),
                warnings: serde_json::from_str(&warnings_s).unwrap_or_default(),
                static_segments: serde_json::from_str(&static_s).unwrap_or_default(),
                blank_frames: serde_json::from_str(&blank_s).unwrap_or_default(),
                contact_sheets: serde_json::from_str(&sheets_s).unwrap_or_default(),
                created_at: r.get(16)?,
            })
        },
    )
    .optional()
    .ok()
    .flatten()
}

fn parse_fps(rate: &str) -> f64 {
    if let Some((num, den)) = rate.split_once('/') {
        let n: f64 = num.parse().unwrap_or(0.0);
        let d: f64 = den.parse().unwrap_or(1.0);
        if d > 0.0 {
            return (n / d * 100.0).round() / 100.0;
        }
    }
    rate.parse().unwrap_or(0.0)
}

pub async fn probe_video(path: &Path) -> Result<VideoMeta, String> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration,size:stream=codec_type,codec_name,width,height,r_frame_rate,sample_rate,channels",
            "-of",
            "json",
        ])
        .arg(path)
        .run_capped()
        .await
        .map_err(|e| format!("ffprobe failed to start: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "ffprobe failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let v: Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("Cannot parse ffprobe output: {e}"))?;
    let duration_sec = v["format"]["duration"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    let size_bytes = v["format"]["size"]
        .as_str()
        .and_then(|s| s.parse::<u64>().ok())
        .or_else(|| std::fs::metadata(path).ok().map(|m| m.len()))
        .unwrap_or(0);
    let streams = v["streams"].as_array().cloned().unwrap_or_default();
    let vstream = streams.iter().find(|s| s["codec_type"] == "video");
    let astream = streams.iter().find(|s| s["codec_type"] == "audio");
    let Some(vs) = vstream else {
        return Err("File has no video stream".into());
    };
    Ok(VideoMeta {
        duration_sec: (duration_sec * 1000.0).round() / 1000.0,
        size_bytes,
        width: vs["width"].as_u64().unwrap_or(0) as u32,
        height: vs["height"].as_u64().unwrap_or(0) as u32,
        fps: parse_fps(vs["r_frame_rate"].as_str().unwrap_or("0")),
        video_codec: vs["codec_name"].as_str().unwrap_or("unknown").into(),
        has_audio: astream.is_some(),
        audio_codec: astream
            .and_then(|a| a["codec_name"].as_str())
            .map(String::from),
        sample_rate: astream
            .and_then(|a| a["sample_rate"].as_str())
            .and_then(|s| s.parse().ok()),
        channels: astream.and_then(|a| a["channels"].as_u64()).map(|n| n as u32),
    })
}

pub fn parse_ebur128(stderr: &str) -> (Option<f64>, Option<f64>) {
    let mut lufs: Option<f64> = None;
    let mut peak: Option<f64> = None;
    for line in stderr.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("I:") {
            if let Some(tok) = rest.split_whitespace().next() {
                if let Ok(v) = tok.parse::<f64>() {
                    lufs = Some((v * 10.0).round() / 10.0);
                }
            }
        } else if let Some(rest) = t.strip_prefix("Peak:") {
            if let Some(tok) = rest.split_whitespace().next() {
                if let Ok(v) = tok.parse::<f64>() {
                    peak = Some((v * 10.0).round() / 10.0);
                }
            }
        }
    }
    (lufs, peak)
}

async fn measure_loudness(path: &Path) -> (Option<f64>, Option<f64>) {
    let out = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "info", "-i"])
        .arg(path)
        .args(["-vn", "-af", "ebur128=peak=true", "-f", "null", "-"])
        .run_capped()
        .await;
    match out {
        Ok(o) => parse_ebur128(&String::from_utf8_lossy(&o.stderr)),
        Err(_) => (None, None),
    }
}

pub fn parse_freezedetect(stderr: &str, total_duration: f64) -> Vec<StaticSegment> {
    let mut out = Vec::new();
    let mut current_start: Option<f64> = None;
    for line in stderr.lines() {
        if !line.contains("lavfi.freezedetect") && !line.contains("freeze_") {
            continue;
        }
        if let Some(idx) = line.find("freeze_start:") {
            let s = line[idx + "freeze_start:".len()..].trim();
            if let Some(tok) = s.split_whitespace().next() {
                if let Ok(v) = tok.parse::<f64>() {
                    current_start = Some(v);
                }
            }
        }
        if let Some(idx) = line.find("freeze_end:") {
            let s = line[idx + "freeze_end:".len()..].trim();
            let end = s
                .split_whitespace()
                .next()
                .and_then(|t| t.parse::<f64>().ok());
            if let (Some(st), Some(en)) = (current_start.take(), end) {
                let dur = (en - st).max(0.0);
                out.push(StaticSegment {
                    start_sec: (st * 100.0).round() / 100.0,
                    end_sec: (en * 100.0).round() / 100.0,
                    duration_sec: (dur * 100.0).round() / 100.0,
                });
            }
        }
    }
    if let Some(st) = current_start {
        if total_duration > st {
            let dur = total_duration - st;
            out.push(StaticSegment {
                start_sec: (st * 100.0).round() / 100.0,
                end_sec: (total_duration * 100.0).round() / 100.0,
                duration_sec: (dur * 100.0).round() / 100.0,
            });
        }
    }
    out
}

pub fn freezedetect_filter(threshold_sec: f64) -> String {
    format!("freezedetect=n={FREEZE_NOISE_FLOOR}:d={threshold_sec:.2}")
}

/// Parses ffmpeg astats metadata output into 1-second RMS buckets and flags sudden loudness
/// jumps (> +6.5 dB into > -13.5 dB) or sustained loud spikes (> -10.5 dB RMS).
pub fn parse_audio_rms_spikes(stdout: &str) -> Vec<AudioSpike> {
    let mut by_sec: std::collections::BTreeMap<u32, Vec<f64>> = std::collections::BTreeMap::new();
    let mut cur_sec: Option<u32> = None;
    for line in stdout.lines() {
        let t = line.trim();
        if t.starts_with("frame:") && t.contains("pts_time:") {
            if let Some(idx) = t.find("pts_time:") {
                let s = &t[idx + "pts_time:".len()..];
                cur_sec = s
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<f64>().ok())
                    .map(|v| v.max(0.0).floor() as u32);
            }
        } else if let Some(val) = t.strip_prefix("lavfi.astats.Overall.RMS_level=") {
            if let (Some(sec), Ok(db)) = (cur_sec, val.trim().parse::<f64>()) {
                if db.is_finite() && db > -80.0 {
                    by_sec.entry(sec).or_default().push(db);
                }
            }
        }
    }
    let mut spikes = Vec::new();
    let mut prev_rms: Option<f64> = None;
    for (sec, vals) in by_sec {
        if vals.is_empty() {
            continue;
        }
        let avg = vals.iter().sum::<f64>() / vals.len() as f64;
        let jump = prev_rms.map(|p| avg - p).unwrap_or(0.0);
        if prev_rms.is_some_and(|p| p > -35.0) && jump > 6.5 && avg > -13.5 {
            spikes.push(AudioSpike {
                at_sec: sec,
                rms_db: (avg * 10.0).round() / 10.0,
                jump_db: (jump * 10.0).round() / 10.0,
                kind: "sudden_loudness_jump".into(),
            });
        } else if avg > -10.5 {
            spikes.push(AudioSpike {
                at_sec: sec,
                rms_db: (avg * 10.0).round() / 10.0,
                jump_db: (jump * 10.0).round() / 10.0,
                kind: "sustained_loud_peak".into(),
            });
        }
        prev_rms = Some(avg);
    }
    spikes
}

/// Parses ffmpeg silencedetect stderr and returns trailing silence duration (seconds) if the
/// audio ends in digital silence reaching the end of the clip.
pub fn parse_trailing_silence(stderr: &str, window_duration: f64) -> Option<f64> {
    let mut last_start: Option<f64> = None;
    let mut last_end: Option<f64> = None;
    for line in stderr.lines() {
        if let Some(rest) = line.split("silence_start:").nth(1) {
            if let Ok(v) = rest.split_whitespace().next().unwrap_or("").parse::<f64>() {
                last_start = Some(v);
                last_end = None;
            }
        } else if let Some(rest) = line.split("silence_end:").nth(1) {
            if let Ok(v) = rest.split_whitespace().next().unwrap_or("").parse::<f64>() {
                last_end = Some(v);
            }
        }
    }
    let start = last_start?;
    let end = last_end.unwrap_or(window_duration);
    if window_duration - end <= 0.35 {
        let dur = (window_duration - start).max(0.0);
        if dur >= 1.4 {
            return Some((dur * 100.0).round() / 100.0);
        }
    }
    None
}

async fn detect_trailing_silence(path: &Path, duration: f64) -> Option<f64> {
    if duration < 3.0 {
        return None;
    }
    let window = duration.min(6.0);
    let ss = (duration - window).max(0.0);
    let out = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-hide_banner",
            "-ss",
            &format!("{ss:.2}"),
            "-i",
        ])
        .arg(path)
        .args([
            "-vn",
            "-af",
            "silencedetect=noise=-55dB:d=1.2",
            "-f",
            "null",
            "-",
        ])
        .run_capped()
        .await
        .ok()?;
    parse_trailing_silence(&String::from_utf8_lossy(&out.stderr), window)
}

async fn detect_audio_spikes(path: &Path) -> Vec<AudioSpike> {
    let out = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(path)
        .args([
            "-vn",
            "-af",
            "astats=metadata=1:reset=1,ametadata=print:key=lavfi.astats.Overall.RMS_level:file=-",
            "-f",
            "null",
            "-",
        ])
        .run_capped()
        .await;
    match out {
        Ok(o) => parse_audio_rms_spikes(&String::from_utf8_lossy(&o.stdout)),
        Err(_) => Vec::new(),
    }
}

/// The shortest stop of the picture that is looked at for stutter.
const SHORT_STOP_SEC: f64 = 0.25;

/// A picture that stops and goes on again and again: each stop is too short for the static check,
/// together they are what the owner sees as a video that hangs. A render that overloads the GPU
/// leaves such stops in every part (1 January 2027: 3 of every 8 seconds, and the check passed).
pub fn stutter_advisory(stops: &[StaticSegment], duration: f64) -> Option<String> {
    let total: f64 = stops.iter().map(|s| s.duration_sec).sum();
    if stops.len() < 4 || duration <= 0.0 || (total / duration < 0.08 && (stops.len() as f64) < duration / 15.0) {
        return None;
    }
    let mut longest: Vec<&StaticSegment> = stops.iter().collect();
    longest.sort_by(|a, b| b.duration_sec.total_cmp(&a.duration_sec));
    let at: Vec<String> = longest.iter().take(8).map(|s| format!("{:.1}s ({:.1}s long)", s.start_sec, s.duration_sec)).collect();
    Some(format!(
        "Stutter advisory: the picture stops {} times, {total:.0}s in all ({:.0}% of the video), for example at {}. Compare two frames inside such a stop: if something should be moving there, the render lost frames (too many 3D renders at once on the GPU, or a clip stuck on one frame). Render those parts again with fewer at once and inspect again. Only holds you planned may stay.",
        stops.len(),
        total / duration * 100.0,
        at.join(", ")
    ))
}

async fn detect_static_segments(path: &Path, threshold_sec: f64, duration: f64) -> Vec<StaticSegment> {
    let filter = freezedetect_filter(threshold_sec);
    let out = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "info", "-i"])
        .arg(path)
        .args(["-an", "-vf", &filter, "-f", "null", "-"])
        .run_capped()
        .await;
    match out {
        Ok(o) => parse_freezedetect(&String::from_utf8_lossy(&o.stderr), duration),
        Err(_) => Vec::new(),
    }
}

pub fn parse_signalstats(stdout: &str) -> Vec<FrameAnomaly> {
    let mut anomalies = Vec::new();
    let mut pts: Option<f64> = None;
    let mut yavg: Option<f64> = None;
    let mut ymin: Option<f64> = None;
    let mut ymax: Option<f64> = None;
    let mut satavg: Option<f64> = None;

    let flush = |anomalies: &mut Vec<FrameAnomaly>,
                 pts: &mut Option<f64>,
                 yavg: &mut Option<f64>,
                 ymin: &mut Option<f64>,
                 ymax: &mut Option<f64>,
                 satavg: &mut Option<f64>| {
        if let (Some(t), Some(ya), Some(sa)) = (*pts, *yavg, *satavg) {
            let range = ymax.unwrap_or(255.0) - ymin.unwrap_or(0.0);
            if ya < 12.0 && range < 22.0 {
                anomalies.push(FrameAnomaly {
                    at_sec: (t * 100.0).round() / 100.0,
                    kind: "black_or_blank".into(),
                    yavg: (ya * 10.0).round() / 10.0,
                    satavg: (sa * 100.0).round() / 100.0,
                });
            } else if ya > 232.0 && sa < 0.35 {
                anomalies.push(FrameAnomaly {
                    at_sec: (t * 100.0).round() / 100.0,
                    kind: "blank_white_or_error_page".into(),
                    yavg: (ya * 10.0).round() / 10.0,
                    satavg: (sa * 100.0).round() / 100.0,
                });
            }
        }
        *pts = None;
        *yavg = None;
        *ymin = None;
        *ymax = None;
        *satavg = None;
    };

    for line in stdout.lines() {
        let t = line.trim();
        if t.starts_with("frame:") && t.contains("pts_time:") {
            flush(&mut anomalies, &mut pts, &mut yavg, &mut ymin, &mut ymax, &mut satavg);
            if let Some(idx) = t.find("pts_time:") {
                let s = &t[idx + "pts_time:".len()..];
                pts = s.split_whitespace().next().and_then(|v| v.parse().ok());
            }
        } else if let Some(v) = t.strip_prefix("lavfi.signalstats.YAVG=") {
            yavg = v.trim().parse().ok();
        } else if let Some(v) = t.strip_prefix("lavfi.signalstats.YMIN=") {
            ymin = v.trim().parse().ok();
        } else if let Some(v) = t.strip_prefix("lavfi.signalstats.YMAX=") {
            ymax = v.trim().parse().ok();
        } else if let Some(v) = t.strip_prefix("lavfi.signalstats.SATAVG=") {
            satavg = v.trim().parse().ok();
        }
    }
    flush(&mut anomalies, &mut pts, &mut yavg, &mut ymin, &mut ymax, &mut satavg);
    anomalies
}

async fn detect_frame_anomalies(path: &Path, duration: f64) -> Vec<FrameAnomaly> {
    let step = if duration <= 30.0 {
        1.0
    } else if duration <= 180.0 {
        2.0
    } else {
        4.0
    };
    let vf = format!("fps=1/{step:.1},scale=320:-2,signalstats,metadata=print:file=-");
    let out = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(path)
        .args(["-an", "-vf", &vf, "-f", "null", "-"])
        .run_capped()
        .await;
    match out {
        Ok(o) => parse_signalstats(&String::from_utf8_lossy(&o.stdout)),
        Err(_) => Vec::new(),
    }
}

async fn generate_contact_sheet(
    video: &Path,
    out_jpg: &Path,
    duration: f64,
    cols: u32,
    rows: u32,
    tile_w: u32,
) -> Result<(), String> {
    if let Some(parent) = out_jpg.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("Cannot create contact sheet folder: {e}"))?;
    }
    let slots = (cols * rows).max(1) as f64;
    let fps_expr = if duration > 0.5 {
        format!("{:.6}", (slots / duration).clamp(0.02, 2.0))
    } else {
        "1".to_string()
    };
    let vf = format!(
        "fps={fps_expr},scale={tile_w}:-2,drawtext=text='%{{pts\\:hms}}':x=6:y=6:fontsize=20:fontcolor=yellow:box=1:boxcolor=black@0.75,tile={cols}x{rows}"
    );
    let out = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-y", "-i"])
        .arg(video)
        .args(["-an", "-vf", &vf, "-frames:v", "1", "-q:v", "3"])
        .arg(out_jpg)
        .run_capped()
        .await
        .map_err(|e| format!("ffmpeg contact sheet failed to start: {e}"))?;
    if !out.status.success() {
        let vf_plain = format!("fps={fps_expr},scale={tile_w}:-2,tile={cols}x{rows}");
        let out2 = Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-y", "-i"])
            .arg(video)
            .args(["-an", "-vf", &vf_plain, "-frames:v", "1", "-q:v", "3"])
            .arg(out_jpg)
            .run_capped()
            .await
            .map_err(|e| format!("ffmpeg contact sheet fallback failed: {e}"))?;
        if !out2.status.success() {
            return Err(format!(
                "Contact sheet failed: {}",
                String::from_utf8_lossy(&out2.stderr).trim()
            ));
        }
    }
    Ok(())
}

/// Formats and escapes a beat subtitle caption for ffmpeg drawtext: [MM:SS] "spoken text"
pub fn format_beat_caption(at_sec: f64, text: &str) -> String {
    let s = at_sec.max(0.0).round() as u64;
    let mm = s / 60;
    let ss = s % 60;
    let clean: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| *c != '\'' && *c != '\"' && *c != '\\' && !c.is_control())
        .take(46)
        .collect();
    let escaped = clean.replace(':', " ").replace('%', " pct");
    if escaped.is_empty() {
        format!("[{mm:02}\\:{ss:02}]")
    } else {
        format!("[{mm:02}\\:{ss:02}] {escaped}")
    }
}

/// Renders a VO-subtitled beat-by-beat contact sheet where each tile captures the midpoint frame
/// of a VO beat with a high-contrast bottom caption bar showing [MM:SS] + spoken words.
async fn generate_vo_beat_contact_sheet(
    video: &Path,
    out_jpg: &Path,
    duration: f64,
    vo_frame_map: &[Value],
) -> Result<(), String> {
    if let Some(parent) = out_jpg.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("Cannot create beat sheet folder: {e}"))?;
    }
    let mut beats: Vec<(f64, String)> = Vec::new();
    if !vo_frame_map.is_empty() {
        let max_tiles = 24usize;
        let n = vo_frame_map.len();
        if n <= max_tiles {
            for item in vo_frame_map {
                let t = item["sampleFrameSec"].as_f64().unwrap_or(0.0).clamp(0.0, (duration - 0.1).max(0.0));
                let txt = item["text"].as_str().unwrap_or("");
                beats.push((t, txt.to_string()));
            }
        } else {
            for i in 0..max_tiles {
                let idx = (i * (n - 1)) / (max_tiles - 1);
                let item = &vo_frame_map[idx];
                let t = item["sampleFrameSec"].as_f64().unwrap_or(0.0).clamp(0.0, (duration - 0.1).max(0.0));
                let txt = item["text"].as_str().unwrap_or("");
                beats.push((t, txt.to_string()));
            }
        }
    } else {
        let count = ((duration / 3.5).ceil() as usize).clamp(1, 16);
        for i in 0..count {
            let t = ((i as f64 + 0.5) * (duration / count as f64)).clamp(0.0, (duration - 0.1).max(0.0));
            beats.push((t, String::new()));
        }
    }
    if beats.is_empty() {
        return Err("No beats to render".into());
    }
    let cols = 2usize.min(beats.len()).max(1);
    let rows = beats.len().div_ceil(cols);

    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-nostdin", "-v", "error", "-y"]);
    let mut parts = Vec::with_capacity(beats.len() + 1);
    let mut labels = Vec::with_capacity(beats.len());
    for (i, (ts, text)) in beats.iter().enumerate() {
        cmd.args(["-ss", &format!("{ts:.2}"), "-i"]).arg(video);
        let cap = format_beat_caption(*ts, text);
        parts.push(format!(
            "[{i}:v]trim=end_frame=1,scale=640:360:force_original_aspect_ratio=decrease,pad=640:360:(ow-iw)/2:(oh-ih)/2:color=black,drawbox=y=ih-46:w=iw:h=46:color=black@0.85:t=fill,drawtext=text='{cap}':x=10:y=h-33:fontsize=18:fontcolor=white[b{i}]"
        ));
        labels.push(format!("[b{i}]"));
    }
    let joined = labels.join("");
    let n = beats.len();
    parts.push(format!("{joined}concat=n={n}:v=1:a=0,tile={cols}x{rows}[sheet]"));
    let graph = parts.join(";");
    let out = cmd
        .args(["-filter_complex", &graph, "-map", "[sheet]", "-frames:v", "1", "-q:v", "2"])
        .arg(out_jpg)
        .run_capped()
        .await
        .map_err(|e| format!("ffmpeg beat sheet failed to start: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "VO beat sheet failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

/// Extracts high-resolution (1280x720) individual JPG frames at specific requested timestamps
/// so the bot can inspect fine details (top-right browser bar, text alignment, row reveals)
/// without squinting at small contact-sheet thumbnails.
/// Checks a 4px vertical strip at the right or left frame edge for dark UI text/icons
/// crossing into a bright panel border (YMIN < 85 while YAVG > 175 and YMAX - YMIN > 160).
pub fn parse_edge_clipping_stats(stdout: &str) -> bool {
    let mut ymin: Option<f64> = None;
    let mut ymax: Option<f64> = None;
    let mut yavg: Option<f64> = None;
    for line in stdout.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("lavfi.signalstats.YMIN=") {
            ymin = v.parse().ok();
        } else if let Some(v) = t.strip_prefix("lavfi.signalstats.YMAX=") {
            ymax = v.parse().ok();
        } else if let Some(v) = t.strip_prefix("lavfi.signalstats.YAVG=") {
            yavg = v.parse().ok();
        }
    }
    match (ymin, ymax, yavg) {
        (Some(mn), Some(mx), Some(avg)) => mn < 85.0 && avg > 175.0 && (mx - mn) > 160.0,
        _ => false,
    }
}

async fn detect_frame_edge_clipping(frame_jpg: &Path) -> Option<&'static str> {
    for (edge, crop) in [
        ("right", "crop=4:ih-200:iw-4:100,signalstats,metadata=mode=print:file=-"),
        ("left", "crop=4:ih-200:0:100,signalstats,metadata=mode=print:file=-"),
    ] {
        let out = Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(frame_jpg)
            .args(["-vf", crop, "-f", "null", "-"])
            .run_capped()
            .await
            .ok();
        if let Some(o) = out {
            if parse_edge_clipping_stats(&String::from_utf8_lossy(&o.stdout)) {
                return Some(edge);
            }
        }
    }
    None
}

/// Detects solid empty white or black margins (e.g. a shrunk 1440x820 browser viewport recorded
/// inside a 1920x1080 display, leaving huge blank white/black space on the right or bottom).
pub fn parse_empty_margin_stats(stdout: &str) -> bool {
    let mut ymin: Option<f64> = None;
    let mut ymax: Option<f64> = None;
    let mut yavg: Option<f64> = None;
    let mut satmax: Option<f64> = None;
    for line in stdout.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("lavfi.signalstats.YMIN=") {
            ymin = v.parse().ok();
        } else if let Some(v) = t.strip_prefix("lavfi.signalstats.YMAX=") {
            ymax = v.parse().ok();
        } else if let Some(v) = t.strip_prefix("lavfi.signalstats.YAVG=") {
            yavg = v.parse().ok();
        } else if let Some(v) = t.strip_prefix("lavfi.signalstats.SATMAX=") {
            satmax = v.parse().ok();
        }
    }
    match (ymin, ymax, yavg, satmax) {
        (Some(mn), Some(mx), Some(avg), Some(sat)) => {
            let solid_white = mn >= 250.0 && avg >= 253.0 && sat <= 2.0;
            let solid_black = mx <= 12.0 && avg <= 5.0;
            solid_white || solid_black
        }
        _ => false,
    }
}

async fn detect_non_full_frame_margin(frame_jpg: &Path) -> Option<&'static str> {
    // Check a 200px right strip and 100px bottom strip (at 1280x720 scaled frames, 160px / 80px).
    for (margin, crop) in [
        ("right", "crop=iw/6:ih*0.7:iw-iw/6:ih*0.15,signalstats,metadata=mode=print:file=-"),
        ("bottom", "crop=iw*0.7:ih/9:iw*0.15:ih-ih/9,signalstats,metadata=mode=print:file=-"),
    ] {
        let out = Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(frame_jpg)
            .args(["-vf", crop, "-f", "null", "-"])
            .run_capped()
            .await
            .ok();
        if let Some(o) = out {
            if parse_empty_margin_stats(&String::from_utf8_lossy(&o.stdout)) {
                return Some(margin);
            }
        }
    }
    None
}

async fn extract_highres_frames(
    video: &Path,
    out_dir: &Path,
    stem: &str,
    short_sha: &str,
    duration: f64,
    timestamps: &[f64],
) -> Vec<(String, std::path::PathBuf)> {
    if timestamps.is_empty() {
        return Vec::new();
    }
    let _ = tokio::fs::create_dir_all(out_dir).await;
    let mut results = Vec::new();
    for (i, &raw_ts) in timestamps.iter().take(24).enumerate() {
        let ts = raw_ts.clamp(0.0, (duration - 0.05).max(0.0));
        let rel = format!("screenshots/qa-frame-{stem}-{short_sha}-{i:02}-{:.1}s.jpg", ts);
        let host = out_dir.join(format!("qa-frame-{stem}-{short_sha}-{i:02}-{:.1}s.jpg", ts));
        let ok = Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-y", "-ss", &format!("{ts:.2}"), "-i"])
            .arg(video)
            .args([
                "-frames:v",
                "1",
                "-vf",
                "scale=1280:720:force_original_aspect_ratio=decrease",
                "-q:v",
                "2",
            ])
            .arg(&host)
            .run_capped()
            .await
            .is_ok_and(|o| o.status.success() && host.is_file());
        if ok {
            results.push((format!("/outputs/{rel}"), host));
        }
    }
    results
}

/// Fast clip-level health check run automatically on record_screen stop.
pub async fn inspect_recording_clip(
    host_path: &Path,
    preview_out: &Path,
    recorded_errors: &[Value],
) -> (Value, f64, Vec<StaticSegment>, Vec<FrameAnomaly>, bool) {
    let meta = probe_video(host_path).await.ok();
    let duration = meta.as_ref().map(|m| m.duration_sec).unwrap_or(0.0);
    let (static_segs, anomalies, sheet_ok) = tokio::join!(
        detect_static_segments(host_path, 3.0, duration),
        detect_frame_anomalies(host_path, duration),
        generate_contact_sheet(host_path, preview_out, duration, 4, 2, 480)
    );
    let has_errors = !recorded_errors.is_empty();
    let mut notes: Vec<String> = Vec::new();
    if has_errors {
        notes.push(format!(
            "ERROR PAGE OR BROWSER FAILURE RECORDED ({} event(s)). Do NOT include those timestamps in the final cut; re-record on the working route.",
            recorded_errors.len()
        ));
    }
    if !anomalies.is_empty() {
        let ts: Vec<String> = anomalies.iter().take(6).map(|a| format!("{:.1}s ({})", a.at_sec, a.kind)).collect();
        notes.push(format!("Detected blank/low-contrast frames at: {}", ts.join(", ")));
    }
    if !static_segs.is_empty() {
        let ts: Vec<String> = static_segs.iter().take(4).map(|s| format!("{:.1}-{:.1}s", s.start_sec, s.end_sec)).collect();
        notes.push(format!("Static/frozen stretches (>3s): {}", ts.join(", ")));
    }
    let health = if has_errors {
        "errors_detected"
    } else if !anomalies.is_empty() {
        "warnings"
    } else {
        "clean"
    };
    let summary = json!({
        "status": health,
        "durationSec": duration,
        "width": meta.as_ref().map(|m| m.width).unwrap_or(0),
        "height": meta.as_ref().map(|m| m.height).unwrap_or(0),
        "fps": meta.as_ref().map(|m| m.fps).unwrap_or(0.0),
        "notes": notes,
    });
    (summary, duration, static_segs, anomalies, sheet_ok.is_ok())
}

fn latest_bot_timing_id(c: &Connection, bot_id: &str) -> Option<String> {
    c.query_row(
        "SELECT id FROM voice_timings WHERE bot_id = ?1 ORDER BY created_at DESC LIMIT 1",
        params![bot_id],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
}

fn build_vo_frame_map(app: &AppState, bot_id: &str, timing_id: Option<&str>) -> (Option<String>, Vec<Value>) {
    let tid = match timing_id {
        Some(id) => Some(id.to_string()),
        None => latest_bot_timing_id(&app.db.conn(), bot_id),
    };
    let Some(tid) = tid else {
        return (None, Vec::new());
    };
    let words = crate::voice::load_words(&app.db.conn(), &tid);
    let Some(words) = words else {
        return (Some(tid), Vec::new());
    };
    let cues = crate::voice::cues(&words, crate::voice::CueOpts::SENTENCES);
    let mapped: Vec<Value> = cues
        .into_iter()
        .take(48)
        .map(|cue| {
            let mid = ((cue.start + cue.end) / 2.0 * 100.0).round() / 100.0;
            json!({
                "startSec": (cue.start * 100.0).round() / 100.0,
                "endSec": (cue.end * 100.0).round() / 100.0,
                "sampleFrameSec": mid,
                "text": cue.text,
            })
        })
        .collect();
    (Some(tid), mapped)
}

/// Core video inspection routine usable by both video_inspect tool and video_assemble.
#[allow(clippy::too_many_arguments)]
pub async fn inspect_video_file(
    app: &AppState,
    bot_id: &str,
    host_path: &Path,
    display_source: &str,
    timing_id: Option<&str>,
    target_lufs: f64,
    static_threshold_sec: f64,
    allow_silent: bool,
    auto_show: bool,
    timestamps: Option<&[f64]>,
    images: &mut Vec<Value>,
) -> Result<Value, String> {
    let sha256 = sha256_file(host_path)?;
    let short_sha = &sha256[..8.min(sha256.len())];
    let meta = probe_video(host_path).await?;
    if meta.duration_sec <= 0.05 || meta.width == 0 || meta.height == 0 {
        return Err("Video file is empty or unreadable by ffprobe".into());
    }

    let stem: String = host_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("video")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .take(40)
        .collect();
    let (used_timing_id, vo_frame_map) = build_vo_frame_map(app, bot_id, timing_id);
    let sheet_rel = format!("screenshots/qa-{stem}-{short_sha}.jpg");
    let sheet_host = crate::broker_files::scratch_root(app, bot_id).join(&sheet_rel);
    let beat_sheet_rel = format!("screenshots/qa-beats-{stem}-{short_sha}.jpg");
    let beat_sheet_host = crate::broker_files::scratch_root(app, bot_id).join(&beat_sheet_rel);

    let screenshots_dir = crate::broker_files::scratch_root(app, bot_id).join("screenshots");
    let req_ts: &[f64] = timestamps.unwrap_or(&[]);
    let (loudness, audio_spikes, trailing_silence, static_segments, blank_frames, sheet_res, beat_sheet_res, extracted_frames) = tokio::join!(
        async {
            if meta.has_audio {
                measure_loudness(host_path).await
            } else {
                (None, None)
            }
        },
        async {
            if meta.has_audio {
                detect_audio_spikes(host_path).await
            } else {
                Vec::new()
            }
        },
        async {
            if meta.has_audio && !allow_silent {
                detect_trailing_silence(host_path, meta.duration_sec).await
            } else {
                None
            }
        },
        detect_static_segments(host_path, SHORT_STOP_SEC.min(static_threshold_sec), meta.duration_sec),
        detect_frame_anomalies(host_path, meta.duration_sec),
        generate_contact_sheet(host_path, &sheet_host, meta.duration_sec, 4, 4, 480),
        generate_vo_beat_contact_sheet(host_path, &beat_sheet_host, meta.duration_sec, &vo_frame_map),
        extract_highres_frames(host_path, &screenshots_dir, &stem, short_sha, meta.duration_sec, req_ts)
    );
    let (lufs, true_peak) = loudness;
    let stutter = stutter_advisory(&static_segments, meta.duration_sec);
    let static_segments: Vec<StaticSegment> = static_segments.into_iter().filter(|s| s.duration_sec >= static_threshold_sec).collect();

    let mut contact_sheets = Vec::new();
    let mut vo_beat_sheet: Option<String> = None;
    if sheet_res.is_ok() {
        contact_sheets.push(format!("/outputs/{sheet_rel}"));
        if auto_show {
            if let Ok(bytes) = tokio::fs::read(&sheet_host).await {
                if let Ok(part) = crate::vision::part("image/jpeg", &bytes) {
                    images.push(part);
                }
            }
        }
    }
    if beat_sheet_res.is_ok() {
        let beat_display = format!("/outputs/{beat_sheet_rel}");
        contact_sheets.push(beat_display.clone());
        vo_beat_sheet = Some(beat_display);
        if auto_show {
            if let Ok(bytes) = tokio::fs::read(&beat_sheet_host).await {
                if let Ok(part) = crate::vision::part("image/jpeg", &bytes) {
                    images.push(part);
                }
            }
        }
    }
    let mut frame_paths: Vec<String> = Vec::with_capacity(extracted_frames.len());
    let mut clipped_edges: Vec<String> = Vec::new();
    let mut empty_margins: Vec<String> = Vec::new();
    for (idx, (disp, host)) in extracted_frames.iter().enumerate() {
        frame_paths.push(disp.clone());
        if let Some(edge) = detect_frame_edge_clipping(host).await {
            clipped_edges.push(format!("{disp} ({edge} edge)"));
        }
        if let Some(margin) = detect_non_full_frame_margin(host).await {
            empty_margins.push(format!("{disp} ({margin} empty margin)"));
        }
        if auto_show && idx < 6 {
            if let Ok(bytes) = tokio::fs::read(host).await {
                if let Ok(part) = crate::vision::part("image/jpeg", &bytes) {
                    images.push(part);
                }
            }
        }
    }

    let mut critical_defects: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    if !meta.has_audio && !allow_silent && meta.duration_sec > 1.5 {
        critical_defects.push("Video has no audio track (pass allowSilent: true only for intentionally silent clips).".into());
    } else if let Some(i) = lufs {
        if i < -50.0 && !allow_silent {
            critical_defects.push(format!("Audio track is effectively silent ({i:.1} LUFS)."));
        } else if (i - target_lufs).abs() > 4.0 {
            warnings.push(format!(
                "Audio loudness is {i:.1} LUFS (target {target_lufs:.1} LUFS; >4 LU off target)."
            ));
        }
    }
    if let Some(tp) = true_peak {
        if tp > -0.2 {
            warnings.push(format!("Audio true peak is {tp:.1} dBFS (risk of clipping; keep <= -1.0 dBFS)."));
        }
    }
    if !audio_spikes.is_empty() {
        let ts: Vec<String> = audio_spikes
            .iter()
            .take(5)
            .map(|s| format!("{}s ({:.1} dBFS, {:+.1} dB {})", s.at_sec, s.rms_db, s.jump_db, s.kind))
            .collect();
        warnings.push(format!(
            "Audio loudness spike(s) detected at {} — check music volume / VO ducking balance.",
            ts.join(", ")
        ));
    }
    if let Some(tsil) = trailing_silence {
        warnings.push(format!(
            "Trailing digital silence detected in the last {tsil:.1}s of the video — check if background music ended early or needs loopTrack: true."
        ));
    }
    if !clipped_edges.is_empty() {
        warnings.push(format!(
            "Edge-clipping advisory: dark UI text/icons touch the frame boundary on {} — verify with view_image and reduce zoom or fix focus so panel text/buttons stay fully inside the frame.",
            clipped_edges.join(", ")
        ));
    }
    if !empty_margins.is_empty() {
        warnings.push(format!(
            "Non-full-frame advisory: solid empty white/black margin detected on {} — content does not fill 1920x1080 (e.g. shrunk browser viewport). Re-record at full 1920x1080 viewport unless letterboxing is intentional.",
            empty_margins.join(", ")
        ));
    }

    warnings.extend(stutter);
    let severe_static_limit = (static_threshold_sec * 2.5).max(5.0);
    for seg in &static_segments {
        if seg.duration_sec >= severe_static_limit {
            critical_defects.push(format!(
                "Severe frozen/static video stretch from {:.1}s to {:.1}s ({:.1}s).",
                seg.start_sec, seg.end_sec, seg.duration_sec
            ));
        } else {
            warnings.push(format!(
                "Static/frozen stretch from {:.1}s to {:.1}s ({:.1}s).",
                seg.start_sec, seg.end_sec, seg.duration_sec
            ));
        }
    }

    let white_error_count = blank_frames
        .iter()
        .filter(|f| f.kind == "blank_white_or_error_page")
        .count();
    let black_count = blank_frames
        .iter()
        .filter(|f| f.kind == "black_or_blank")
        .count();
    if white_error_count >= 2 {
        let ts: Vec<String> = blank_frames
            .iter()
            .filter(|f| f.kind == "blank_white_or_error_page")
            .take(5)
            .map(|f| format!("{:.1}s", f.at_sec))
            .collect();
        critical_defects.push(format!(
            "Multiple blank-white / likely 404-error frames detected at {} (YAVG>232, SATAVG<0.35). Verify the contact sheet and re-record any error page.",
            ts.join(", ")
        ));
    } else if white_error_count == 1 {
        let t = blank_frames
            .iter()
            .find(|f| f.kind == "blank_white_or_error_page")
            .map(|f| f.at_sec)
            .unwrap_or(0.0);
        warnings.push(format!("Blank-white / low-contrast frame at {t:.1}s — verify on contact sheet."));
    }
    if black_count >= 2 {
        let ts: Vec<String> = blank_frames
            .iter()
            .filter(|f| f.kind == "black_or_blank")
            .take(5)
            .map(|f| format!("{:.1}s", f.at_sec))
            .collect();
        warnings.push(format!("Black/empty frames detected at {}.", ts.join(", ")));
    }

    // Visual advisories computed directly on this file (also useful when video_inspect is
    // called on its own, without a fresh assembly).
    let mut visual_advisories: Vec<String> = Vec::new();
    if !display_source.contains("/recordings/") {
        visual_advisories.extend(crate::video_visual_checks::bottom_cut_advisories(host_path).await);
        visual_advisories.extend(crate::video_visual_checks::jump_back_advisories(host_path).await);
    }
    let assembly_advisories = load_assembly_advisories(&app.db.conn(), &sha256);
    for a in assembly_advisories.iter().chain(visual_advisories.iter()) {
        if !warnings.contains(a) {
            warnings.push(a.clone());
        }
    }
    let unresolved: Vec<String> = warnings
        .iter()
        .filter(|w| w.contains("advisory") || w.contains("Advisory"))
        .cloned()
        .collect();

    let passed = critical_defects.is_empty();
    let record = QaRecord {
        sha256: sha256.clone(),
        bot_id: bot_id.to_string(),
        source_path: display_source.to_string(),
        passed,
        duration_sec: meta.duration_sec,
        width: meta.width,
        height: meta.height,
        fps: meta.fps,
        has_audio: meta.has_audio,
        lufs,
        true_peak,
        critical_defects: critical_defects.clone(),
        warnings: warnings.clone(),
        static_segments: static_segments.clone(),
        blank_frames: blank_frames.clone(),
        contact_sheets: contact_sheets.clone(),
        created_at: now(),
    };
    save_qa(&app.db.conn(), &record)?;

    let next = if passed && !unresolved.is_empty() {
        "QA passed technical checks, but unresolved advisories remain (see unresolvedAdvisories). Inspect those timestamps on full-res frames and fix them, or confirm each is intentional. The final summary must list unresolved advisories and must NOT say 'no advisories'."
    } else if passed {
        "Inspect BOTH attached contact sheets (especially voBeatSheet with burned-in [MM:SS] VO subtitles) to confirm every beat's visual matches the spoken words, off-center panels are in focus, zero overlapping lines/text, and zero repeated clips, then call share."
    } else {
        "QA FAILED with critical defects. Fix the listed defects, rebuild the video, and run video_inspect again before calling share."
    };

    Ok(json!({
        "sha256": sha256,
        "passed": passed,
        "criticalDefects": critical_defects,
        "warnings": warnings,
        "unresolvedAdvisories": unresolved,
        "assemblyAdvisories": assembly_advisories,
        "metadata": meta,
        "audio": {
            "hasAudio": meta.has_audio,
            "lufs": lufs,
            "truePeakDbfs": true_peak,
            "targetLufs": target_lufs,
            "spikes": audio_spikes,
        },
        "staticSegments": static_segments,
        "blankOrWashedFrames": blank_frames,
        "contactSheets": contact_sheets,
        "voBeatSheet": vo_beat_sheet,
        "framePaths": frame_paths,
        "timingId": used_timing_id,
        "voFrameMap": vo_frame_map,
        "next": next,
    }))
}

/// Checks whether a newer screen recording exists in /outputs/recordings than video_mtime.
pub fn find_newer_recordings(recordings_dir: &Path, video_path: &Path, video_mtime: SystemTime) -> Vec<String> {
    let mut newer = Vec::new();
    let Ok(entries) = std::fs::read_dir(recordings_dir) else {
        return newer;
    };
    let video_canon = std::fs::canonicalize(video_path).ok();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() || !is_video_file(&p) {
            continue;
        }
        if video_canon.as_ref().is_some_and(|vc| std::fs::canonicalize(&p).ok().as_ref() == Some(vc)) {
            continue;
        }
        let Ok(m) = entry.metadata().and_then(|m| m.modified()) else {
            continue;
        };
        if let Ok(delta) = m.duration_since(video_mtime) {
            if delta >= Duration::from_millis(1500) {
                if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                    newer.push(name.to_string());
                }
            }
        }
    }
    newer.sort();
    newer
}

/// Hard delivery gate enforced by share_file for video deliverables.
pub fn check_video_share_gate(
    app: &AppState,
    bot_id: &str,
    host_path: &Path,
    allow_raw: bool,
) -> Result<Option<QaRecord>, String> {
    if !is_video_file(host_path) {
        return Ok(None);
    }
    if allow_raw {
        return Ok(None);
    }
    let sha256 = sha256_file(host_path)?;
    let short_sha = &sha256[..8.min(sha256.len())];
    let Some(qa) = load_qa(&app.db.conn(), &sha256) else {
        return Err(format!(
            "Share blocked: run video_inspect on this exact video before sharing (no QA record for sha256 {short_sha}). Call video_inspect first, inspect its contact sheet, and fix any defects."
        ));
    };
    if !qa.passed {
        return Err(format!(
            "Share blocked: video_inspect FAILED for sha256 {short_sha} with critical defect(s): {}. Fix them, rebuild the video, and re-run video_inspect before sharing.",
            qa.critical_defects.join(" | ")
        ));
    }
    if let Ok(video_mtime) = std::fs::metadata(host_path).and_then(|m| m.modified()) {
        let rec_dir = crate::broker_files::scratch_root(app, bot_id).join("recordings");
        let newer = find_newer_recordings(&rec_dir, host_path, video_mtime);
        if !newer.is_empty() {
            return Err(format!(
                "Share blocked: newer screen recording(s) exist after this video was built ({}). Rebuild the final video to include the new recording(s), run video_inspect on the rebuilt file, and then share.",
                newer.join(", ")
            ));
        }
    }
    Ok(Some(qa))
}

pub fn tools() -> Vec<Value> {
    vec![json!({
        "type": "function",
        "function": {
            "name": "video_inspect",
            "description": "Inspect a video in one fast call before sharing (mandatory for all final videos). Runs ffprobe metadata, ebur128 loudness (-14 LUFS target), freezedetect for static/frozen stretches, blank/washed-out/404 frame detection, generates a 16-frame timestamped contact sheet (automatically shown to you as an image), cross-references voice_timings into a VO-phrase -> frame timestamp map, and saves the SHA-256 QA record required by share.",
            "parameters": {
                "type": "object",
                "properties": {
                    "source": { "type": "string", "description": "Relative /outputs path (e.g. work/final.mp4 or recordings/tour.mp4)." },
                    "path": { "type": "string", "description": "Relative workspace file path (use source or path, not both)." },
                    "timingId": { "type": "string", "description": "Optional voice_timings id to cross-reference VO phrases against frame timestamps (defaults to latest bot timing)." },
                    "targetLufs": { "type": "number", "description": "Target integrated loudness in LUFS (default -14.0)." },
                    "staticThresholdSec": { "type": "number", "description": "Minimum frozen/static stretch in seconds to flag (default 2.0)." },
                    "allowSilent": { "type": "boolean", "description": "Set true only for intentionally silent video clips." },
                    "autoShow": { "type": "boolean", "description": "Automatically attach the contact sheet image to this tool response (default true)." },
                    "timestamps": { "type": "array", "items": { "type": "number" }, "description": "Optional list of up to 16 timestamps (seconds) to extract full-resolution 1280x720 JPG frames into framePaths (/outputs/screenshots/...) for crisp inspection with view_image (top-right browser bar, text alignment, reveals, side panels)." }
                },
                "additionalProperties": false
            }
        }
    })]
}

pub fn handles(name: &str) -> bool {
    name == "video_inspect"
}

pub async fn run(
    app: &AppState,
    bot: &Bot,
    _name: &str,
    v: &Value,
    images: &mut Vec<Value>,
) -> Result<Value, String> {
    let (rel, scratch) = match (v["path"].as_str(), v["source"].as_str()) {
        (Some(p), None) => (p, false),
        (None, Some(s)) => (s, true),
        _ => return Err("Give either source (relative /outputs path) or path (relative workspace path)".into()),
    };
    let _ = crate::storage::ensure_named_local(app, &bot.id, rel, scratch).await;
    let host_path = crate::broker_files::resolve_named(app, &bot.id, rel, scratch)?;
    if !host_path.is_file() {
        return Err("Video file not found".into());
    }
    let display_source = if scratch {
        format!("/outputs/{rel}")
    } else {
        rel.to_string()
    };
    let timing_id = v["timingId"].as_str();
    let target_lufs = v["targetLufs"].as_f64().unwrap_or(DEFAULT_TARGET_LUFS);
    let static_threshold = v["staticThresholdSec"]
        .as_f64()
        .unwrap_or(DEFAULT_STATIC_THRESHOLD_SEC)
        .clamp(0.5, 30.0);
    let allow_silent = v["allowSilent"].as_bool().unwrap_or(false);
    let auto_show = v["autoShow"].as_bool().unwrap_or(true);

    let req_timestamps: Vec<f64> = v["timestamps"]
        .as_array()
        .map(|arr| arr.iter().filter_map(|x| x.as_f64()).take(16).collect())
        .unwrap_or_default();
    inspect_video_file(
        app,
        &bot.id,
        &host_path,
        &display_source,
        timing_id,
        target_lufs,
        static_threshold,
        allow_silent,
        auto_show,
        if req_timestamps.is_empty() { None } else { Some(&req_timestamps) },
        images,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use crate::{db::Db, runner::{App, Config}};

    fn fixture() -> (AppState, String, PathBuf) {
        let dir = std::env::temp_dir().join(format!("zev-vqa-{}", crate::short_id()));
        let db = Db::open(Path::new(":memory:")).unwrap();
        let bot = db.create_bot("Video Editor", "#10b981", "orb", "pi", None, false);
        let cfg = Config {
            data_dir: dir.join("data"),
            workspace: dir.join("work"),
            user_name: "Owner".into(),
            bin_dir: dir.join("bin"),
            api_url: "http://localhost".into(),
            bot_token: "t".into(),
            run_timeout: Duration::from_secs(60),
            default_harness: "pi".into(),
        };
        (App::new(db, cfg, None), bot.id, dir)
    }

    #[test]
    fn parses_ebur128_freezedetect_and_signalstats() {
        let ebu = "Summary:\n  Integrated loudness:\n    I:         -14.3 LUFS\n  True peak:\n    Peak:       -1.3 dBFS\n";
        assert_eq!(parse_ebur128(ebu), (Some(-14.3), Some(-1.3)));

        let frz = "[freezedetect @ 0x1] lavfi.freezedetect.freeze_start: 4.50\n[freezedetect @ 0x1] lavfi.freezedetect.freeze_end: 9.25\n";
        let segs = parse_freezedetect(frz, 20.0);
        assert_eq!(segs.len(), 1);
        assert_eq!((segs[0].start_sec, segs[0].end_sec, segs[0].duration_sec), (4.5, 9.25, 4.75));

        let sig = "frame:0 pts:0 pts_time:2.0\nlavfi.signalstats.YMIN=5\nlavfi.signalstats.YAVG=234.1\nlavfi.signalstats.YMAX=250\nlavfi.signalstats.SATAVG=0.18\nframe:1 pts:1 pts_time:4.0\nlavfi.signalstats.YMIN=2\nlavfi.signalstats.YAVG=4.0\nlavfi.signalstats.YMAX=10\nlavfi.signalstats.SATAVG=0.0\n";
        let anom = parse_signalstats(sig);
        assert_eq!(anom.len(), 2);
        assert_eq!(anom[0].kind, "blank_white_or_error_page");
        assert_eq!(anom[1].kind, "black_or_blank");
    }

    #[test]
    fn share_gate_blocks_uninspected_failed_and_stale_videos() {
        let (app, bot, dir) = fixture();
        let out_dir = app.cfg.data_dir.join("outputs").join(&bot);
        let rec_dir = out_dir.join("recordings");
        std::fs::create_dir_all(&rec_dir).unwrap();
        let video = out_dir.join("final.mp4");
        std::fs::write(&video, b"fake-mp4-bytes-v1").unwrap();

        let err = check_video_share_gate(&app, &bot, &video, false).unwrap_err();
        assert!(err.contains("video_inspect"), "{err}");

        assert!(check_video_share_gate(&app, &bot, &video, true).unwrap().is_none());

        let sha = sha256_file(&video).unwrap();
        let mut rec = QaRecord {
            sha256: sha.clone(),
            bot_id: bot.clone(),
            source_path: "/outputs/final.mp4".into(),
            passed: false,
            duration_sec: 10.0,
            width: 1920,
            height: 1080,
            fps: 60.0,
            has_audio: true,
            lufs: Some(-14.0),
            true_peak: Some(-1.2),
            critical_defects: vec!["404 page detected".into()],
            warnings: vec![],
            static_segments: vec![],
            blank_frames: vec![],
            contact_sheets: vec![],
            created_at: now(),
        };
        save_qa(&app.db.conn(), &rec).unwrap();
        let err2 = check_video_share_gate(&app, &bot, &video, false).unwrap_err();
        assert!(err2.contains("404 page detected"), "{err2}");

        rec.passed = true;
        rec.critical_defects.clear();
        save_qa(&app.db.conn(), &rec).unwrap();
        assert!(check_video_share_gate(&app, &bot, &video, false).unwrap().is_some());

        std::thread::sleep(Duration::from_millis(2100));
        std::fs::write(rec_dir.join("v4_pricing-9ae50e57.mp4"), b"newer-recording").unwrap();
        let err3 = check_video_share_gate(&app, &bot, &video, false).unwrap_err();
        assert!(err3.contains("v4_pricing-9ae50e57.mp4"), "{err3}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn video_inspect_runs_on_real_synthetic_mp4_and_gates_share() {
        if !crate::screen::on_path("ffmpeg") || !crate::screen::on_path("ffprobe") {
            return;
        }
        let (app, bot, dir) = fixture();
        let out_dir = app.cfg.data_dir.join("outputs").join(&bot);
        std::fs::create_dir_all(&out_dir).unwrap();
        let video = out_dir.join("sample.mp4");
        let st = std::process::Command::new("ffmpeg")
            .args([
                "-nostdin", "-v", "error", "-y",
                "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30:duration=3",
                "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=3",
                "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac",
            ])
            .arg(&video)
            .status()
            .unwrap();
        assert!(st.success());

        let mut images = Vec::new();
        let res = inspect_video_file(
            &app, &bot, &video, "/outputs/sample.mp4", None, -14.0, 2.0, false, true, Some(&[0.5, 1.5]), &mut images,
        )
        .await
        .unwrap();
        assert_eq!(res["passed"], true, "{res}");
        assert_eq!(res["metadata"]["width"], 640);
        assert_eq!(res["audio"]["hasAudio"], true);
        assert!(!images.is_empty(), "contact sheet should be attached");
        assert!(check_video_share_gate(&app, &bot, &video, false).unwrap().is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn many_short_stops_are_named_and_a_few_holds_are_not() {
        let stop = |start_sec: f64, duration_sec: f64| StaticSegment { start_sec, end_sec: start_sec + duration_sec, duration_sec };
        let broken: Vec<_> = (0..60).map(|i| stop(i as f64 * 8.0 + 4.6, 2.9)).collect();
        let said = stutter_advisory(&broken, 515.0).unwrap();
        assert!(said.contains("stops 60 times") && said.contains("advisory"), "{said}");
        assert!(stutter_advisory(&[stop(3.0, 0.5), stop(40.0, 1.0), stop(70.0, 0.4), stop(100.0, 0.5), stop(200.0, 0.6)], 515.0).is_none());
        assert!(stutter_advisory(&[], 0.0).is_none());
    }

    #[test]
    fn tunes_freezedetect_and_detects_audio_spikes_and_formats_beat_captions() {
        let f = freezedetect_filter(3.0);
        assert!(f.contains("n=0.0005"), "expected tight noise floor: {f}");
        assert!(f.contains("d=3.00"), "{f}");

        let sample = "frame:0 pts:0 pts_time:0.5
lavfi.astats.Overall.RMS_level=-18.0
frame:1 pts:1 pts_time:1.5
lavfi.astats.Overall.RMS_level=-17.5
frame:2 pts:2 pts_time:2.5
lavfi.astats.Overall.RMS_level=-10.0
frame:3 pts:3 pts_time:3.5
lavfi.astats.Overall.RMS_level=-9.5
";
        let spikes = parse_audio_rms_spikes(sample);
        assert_eq!(spikes.len(), 2, "{spikes:?}");
        assert_eq!(spikes[0].at_sec, 2);
        assert_eq!(spikes[0].kind, "sudden_loudness_jump");
        assert_eq!(spikes[1].at_sec, 3);
        assert_eq!(spikes[1].kind, "sustained_loud_peak");

        let cap = format_beat_caption(84.96, "No code, no setup fees!");
        assert!(cap.starts_with("[01\\:25] No code"), "{cap}");
    }

    #[tokio::test]
    async fn ffmpeg_capture_keeps_the_tail_and_bounds_memory() {
        let mut cmd = Command::new("python3");
        cmd.args([
            "-c",
            "import sys; sys.stdout.write('H'* (3*1024*1024) + 'STDOUT_TAIL'); sys.stderr.write('E'* (3*1024*1024) + 'STDERR_TAIL')",
        ]);
        let out = capped_output(&mut cmd).await.unwrap();
        assert!(out.status.success());
        assert!(out.stdout.len() <= MAX_FFMPEG_CAPTURE, "{}", out.stdout.len());
        assert!(out.stderr.len() <= MAX_FFMPEG_CAPTURE, "{}", out.stderr.len());
        assert!(String::from_utf8_lossy(&out.stdout).ends_with("STDOUT_TAIL"));
        assert!(String::from_utf8_lossy(&out.stderr).ends_with("STDERR_TAIL"));
    }

    fn rss_kb() -> u64 {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        status
            .lines()
            .find_map(|l| l.strip_prefix("VmRSS:"))
            .and_then(|v| v.split_whitespace().next())
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    }

    #[tokio::test]
    async fn video_inspect_on_1080p_keeps_botd_memory_bounded() {
        if !crate::screen::on_path("ffmpeg") || !crate::screen::on_path("ffprobe") {
            return;
        }
        let (app, bot, dir) = fixture();
        let out_dir = app.cfg.data_dir.join("outputs").join(&bot);
        std::fs::create_dir_all(&out_dir).unwrap();
        let video = out_dir.join("final1080.mp4");
        let st = std::process::Command::new("ffmpeg")
            .args([
                "-nostdin", "-v", "error", "-y",
                "-f", "lavfi", "-i", "testsrc2=size=1920x1080:rate=30:duration=12",
                "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=12",
                "-c:v", "libx264", "-pix_fmt", "yuv420p", "-preset", "ultrafast", "-c:a", "aac",
            ])
            .arg(&video)
            .status()
            .unwrap();
        assert!(st.success());

        let before = rss_kb();
        let peak = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(before));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let peak_t = peak.clone();
        let stop_t = stop.clone();
        let sampler = std::thread::spawn(move || {
            while !stop_t.load(std::sync::atomic::Ordering::Relaxed) {
                peak_t.fetch_max(rss_kb(), std::sync::atomic::Ordering::Relaxed);
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
        });
        let mut images = Vec::new();
        let res = inspect_video_file(
            &app, &bot, &video, "/outputs/final1080.mp4", None, -14.0, 2.0, false, true, None, &mut images,
        )
        .await
        .unwrap();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = sampler.join();
        let peak = peak.load(std::sync::atomic::Ordering::Relaxed);
        let delta_mb = (peak.saturating_sub(before) as f64) / 1024.0;
        let unbounded_mb = 12.0 * 4.0 * 1920.0 * 1080.0 * 3.0 / 1024.0 / 1024.0;
        eprintln!(
            "MEM video_inspect rss_before_kb={before} rss_peak_kb={peak} delta_peak_mb={delta_mb:.1} unbounded_retain_mb={unbounded_mb:.1} passed={}",
            res["passed"]
        );
        assert!(
            delta_mb < 120.0,
            "video_inspect grew botd RSS by {delta_mb:.1} MiB; a 12s 1080p inspect must stay bounded"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
