//! Free VPS reel render queue worker (Phase 1).
//!
//! Runs strictly one `render_reel` job at a time with:
//! - A disk-space guard (default 8 GB free required on the media mount).
//! - CPU/RAM/IO capping (`systemd-run --user --scope -p CPUQuota=200% -p MemoryMax=2G` when
//!   available, gracefully falling back to `nice -n 19 ionice -c 3`, plus `ffmpeg -threads 2`).
//! - A per-job temporary directory that is always removed on success or failure.
//! - Final outputs in `<data_dir>/media/reels/<reel_id>.mp4` and `<reel_id>.jpg`.
//! - An opt-in retention cleanup helper for published reels (default 14 days, never runs
//!   automatically without explicit opt-in).

use crate::AppState;
use crate::db::now;
use crate::queue::Job;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use tokio::process::Command;

/// Default minimum free disk space required before starting a render (8 GiB).
pub const DEFAULT_MIN_FREE_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// Default retention window for opt-in cleanup of published reel files (14 days).
pub const DEFAULT_RETENTION_DAYS: i64 = 14;

/// Strictly one render job at a time so concurrent renders never starve the VPS.
static RENDER_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static SYSTEMD_RUN_OK: OnceLock<bool> = OnceLock::new();
static SUBTITLES_OK: OnceLock<bool> = OnceLock::new();

pub fn min_free_bytes() -> u64 {
    std::env::var("ZEV_RENDER_MIN_FREE_BYTES")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_MIN_FREE_BYTES)
}

/// Returns free bytes on the filesystem containing `path` using POSIX `df -B1 -P`.
pub fn free_disk_bytes(path: &Path) -> Result<u64, String> {
    let check_path = if path.exists() {
        path.to_path_buf()
    } else {
        path.ancestors()
            .find(|p| p.exists())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("/"))
    };
    let out = std::process::Command::new("df")
        .args(["-B1", "-P"])
        .arg(&check_path)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Could not check free disk space: {e}"))?;
    if !out.status.success() {
        return Err("df failed while checking disk space".into());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    parse_df_available_bytes(&text).ok_or_else(|| "Could not parse free disk space from df".into())
}

pub fn parse_df_available_bytes(df_output: &str) -> Option<u64> {
    let line = df_output.lines().nth(1)?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    // POSIX df -P columns: Filesystem 1B-blocks Used Available Capacity Mounted-on
    cols.get(3)?.parse::<u64>().ok()
}

pub fn check_disk_guard(path: &Path, min_bytes: u64) -> Result<u64, String> {
    let avail = free_disk_bytes(path)?;
    if avail < min_bytes {
        let avail_gb = avail as f64 / (1024.0 * 1024.0 * 1024.0);
        let min_gb = min_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        return Err(format!(
            "Render deferred: only {avail_gb:.1} GB free on media mount (minimum {min_gb:.1} GB required)"
        ));
    }
    Ok(avail)
}

pub fn disk_status(data_dir: &Path) -> Value {
    let media_dir = data_dir.join("media");
    let min_bytes = min_free_bytes();
    match free_disk_bytes(&media_dir) {
        Ok(avail) => json!({
            "freeBytes": avail,
            "freeGb": ((avail as f64 / (1024.0 * 1024.0 * 1024.0)) * 10.0).round() / 10.0,
            "minFreeBytes": min_bytes,
            "minFreeGb": ((min_bytes as f64 / (1024.0 * 1024.0 * 1024.0)) * 10.0).round() / 10.0,
            "ok": avail >= min_bytes,
        }),
        Err(e) => json!({
            "ok": false,
            "error": e,
            "minFreeBytes": min_bytes,
        }),
    }
}

/// RAII guard that removes a per-job temporary directory on drop (success or failure).
pub struct TempDirGuard {
    pub path: PathBuf,
}

impl TempDirGuard {
    pub fn create(base: &Path, job_id: &str) -> Result<Self, String> {
        let safe_id: String = job_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(64)
            .collect();
        let dir = base.join("media").join("tmp").join(if safe_id.is_empty() {
            crate::short_id()
        } else {
            safe_id
        });
        std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create render temp dir: {e}"))?;
        Ok(Self { path: dir })
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[derive(Clone, Debug)]
pub struct RenderSpec {
    pub source_path: PathBuf,
    pub start_sec: Option<f64>,
    pub end_sec: Option<f64>,
    pub hook_overlay: Option<String>,
    pub audio_track_path: Option<PathBuf>,
    pub audio_volume: f64,
    /// Word-timed SRT captions to burn in (times relative to the cut).
    pub subtitles_path: Option<PathBuf>,
}

/// The ffmpeg `subtitles` filter for an SRT, styled for 9:16 (bottom safe area kept clear).
fn subtitles_filter(path: &Path) -> Option<String> {
    let p = path.to_string_lossy();
    if p.contains(['\'', '\\', ',', ';', '[', ']']) {
        return None;
    }
    let escaped = p.replace(':', "\\:");
    Some(format!(
        "subtitles=filename='{escaped}':force_style='FontName=Noto Sans,FontSize=13,Bold=1,PrimaryColour=&H00FFFFFF,OutlineColour=&H00000000,BorderStyle=1,Outline=2,Shadow=0,Alignment=2,MarginV=70'"
    ))
}

fn escape_drawtext(s: &str) -> String {
    s.trim()
        .chars()
        .take(120)
        .filter(|c| !c.is_control())
        .map(|c| match c {
            '\\' => "\\\\".to_string(),
            ':' => "\\:".to_string(),
            '\'' => "\\'".to_string(),
            '%' => "\\%".to_string(),
            _ => c.to_string(),
        })
        .collect()
}

/// Builds the ffmpeg argument list for cutting, cropping/scaling to 9:16 (1080x1920),
/// optional clean hook text overlay, and optional background audio track from library.
pub fn build_ffmpeg_args(spec: &RenderSpec, output_mp4: &Path) -> Vec<String> {
    let mut args = vec!["-y".to_string(), "-hide_banner".to_string(), "-loglevel".to_string(), "error".to_string()];

    if let Some(start) = spec.start_sec.filter(|s| *s > 0.0) {
        args.push("-ss".into());
        args.push(format!("{start:.3}"));
    }

    args.push("-i".into());
    args.push(spec.source_path.to_string_lossy().into_owned());

    let has_audio = spec.audio_track_path.as_ref().is_some_and(|p| p.exists());
    if let Some(audio) = spec.audio_track_path.as_ref().filter(|p| p.exists()) {
        args.push("-stream_loop".into());
        args.push("-1".into());
        args.push("-i".into());
        args.push(audio.to_string_lossy().into_owned());
    }

    if let Some(dur) = match (spec.start_sec, spec.end_sec) {
        (Some(s), Some(e)) if e > s => Some(e - s),
        (None, Some(e)) if e > 0.0 => Some(e),
        _ => None,
    } {
        args.push("-t".into());
        args.push(format!("{dur:.3}"));
    }

    let mut vf = "scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920,setsar=1".to_string();
    if let Some(hook) = spec.hook_overlay.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let escaped = escape_drawtext(hook);
        vf.push_str(&format!(
            ",drawtext=text='{escaped}':fontcolor=white:fontsize=54:box=1:boxcolor=black@0.55:boxborderw=18:x=(w-text_w)/2:y=220"
        ));
    }
    if let Some(sub) = spec.subtitles_path.as_deref().and_then(subtitles_filter) {
        vf.push(',');
        vf.push_str(&sub);
    }

    if has_audio {
        let vol = spec.audio_volume.clamp(0.05, 1.0);
        args.push("-filter_complex".into());
        args.push(format!(
            "[0:v]{vf}[vout];[1:a]volume={vol:.2}[bg];[0:a][bg]amix=inputs=2:duration=first:dropout_transition=2[aout]"
        ));
        args.push("-map".into());
        args.push("[vout]".into());
        args.push("-map".into());
        args.push("[aout]".into());
    } else {
        args.push("-vf".into());
        args.push(vf);
    }

    args.extend([
        "-threads".into(),
        "2".into(),
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "fast".into(),
        "-crf".into(),
        "23".into(),
        "-c:a".into(),
        "aac".into(),
        "-b:a".into(),
        "128k".into(),
        "-movflags".into(),
        "+faststart".into(),
        "-shortest".into(),
        output_mp4.to_string_lossy().into_owned(),
    ]);

    args
}

/// Wraps an ffmpeg invocation with resource caps:
/// - `systemd-run --user --scope -p CPUQuota=200% -p MemoryMax=2G -- nice -n 19 ionice -c 3 ffmpeg ...`
///   when `systemd-run` is available on the host.
/// - Graceful fallback to `nice -n 19 ionice -c 3 ffmpeg ...` otherwise.
pub fn wrap_capped_command(
    ffmpeg_args: &[String],
    use_systemd_run: bool,
    use_nice: bool,
    use_ionice: bool,
) -> (String, Vec<String>) {
    let mut chain: Vec<String> = Vec::new();
    if use_systemd_run {
        chain.extend([
            "systemd-run".into(),
            "--user".into(),
            "--scope".into(),
            "-q".into(),
            "-p".into(),
            "CPUQuota=200%".into(),
            "-p".into(),
            "MemoryMax=2G".into(),
            "--".into(),
        ]);
    }
    if use_nice {
        chain.extend(["nice".into(), "-n".into(), "19".into()]);
    }
    if use_ionice {
        chain.extend(["ionice".into(), "-c".into(), "3".into()]);
    }
    chain.push("ffmpeg".into());
    chain.extend(ffmpeg_args.iter().cloned());
    let program = chain.remove(0);
    (program, chain)
}

fn bin_exists(name: &str) -> bool {
    std::process::Command::new("which")
        .arg(name)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Whether this ffmpeg was built with libass (the `subtitles` filter).
fn subtitles_available() -> bool {
    *SUBTITLES_OK.get_or_init(|| {
        std::process::Command::new("ffmpeg")
            .args(["-hide_banner", "-filters"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.split_whitespace().nth(1) == Some("subtitles")))
    })
}

fn systemd_run_available() -> bool {
    *SYSTEMD_RUN_OK.get_or_init(|| {
        std::process::Command::new("systemd-run")
            .args(["--user", "--scope", "-q", "--", "true"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

async fn run_capped_ffmpeg(ffmpeg_args: &[String]) -> Result<(), String> {
    run_capped_ffmpeg_tracked(ffmpeg_args, |_| {}).await
}

/// Same as `run_capped_ffmpeg`, reporting ffmpeg's progress as it renders.
async fn run_capped_ffmpeg_tracked(ffmpeg_args: &[String], on: impl FnMut(crate::agents::FfProgress) + Send) -> Result<(), String> {
    let mut tracked: Vec<String> = crate::agents::FFMPEG_PROGRESS.iter().map(|a| a.to_string()).collect();
    tracked.extend_from_slice(ffmpeg_args);
    let (prog, args) = wrap_capped_command(
        &tracked,
        systemd_run_available(),
        bin_exists("nice"),
        bin_exists("ionice"),
    );
    let mut cmd = Command::new(&prog);
    cmd.args(&args).stdin(Stdio::null()).kill_on_drop(true);
    let out = crate::agents::ffmpeg_tracked(&mut cmd, on)
        .await
        .map_err(|e| format!("Failed to start {prog}: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let msg: String = stderr.trim().chars().take(400).collect();
        return Err(if msg.is_empty() {
            format!("ffmpeg exited with status {}", out.status)
        } else {
            format!("ffmpeg failed: {msg}")
        });
    }
    Ok(())
}

/// Resolves a reel's source video path against allowed directories (workspace, data_dir, or absolute existing file).
fn resolve_source_path(app: &AppState, raw: &str) -> Result<PathBuf, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("Reel has no source video path".into());
    }
    if s.starts_with("http://") || s.starts_with("https://") {
        return Err("Source video is a remote URL; download it locally first before rendering".into());
    }
    let candidate = PathBuf::from(s);
    if candidate.is_absolute() && candidate.exists() {
        return Ok(candidate);
    }
    let in_ws = app.cfg.workspace.join(s.trim_start_matches('/'));
    if in_ws.exists() {
        return Ok(in_ws);
    }
    let in_data = app.cfg.data_dir.join(s.trim_start_matches('/'));
    if in_data.exists() {
        return Ok(in_data);
    }
    Err(format!("Source video file not found: {s}"))
}

/// Executes a `render_reel` job from the durable `jobs` queue.
pub async fn execute_render_reel(app: &AppState, job: &Job) -> Result<Value, String> {
    let _render_guard = RENDER_LOCK.lock().await;

    let reel_id = job.payload["reelId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("Missing reelId in render_reel job payload")?
        .to_string();

    let reels_dir = app.cfg.data_dir.join("media").join("reels");
    std::fs::create_dir_all(&reels_dir).map_err(|e| format!("Cannot create reels dir: {e}"))?;

    // Disk guard before touching ffmpeg or temp files.
    if let Err(e) = check_disk_guard(&reels_dir, min_free_bytes()) {
        mark_reel_failed(app, &reel_id);
        return Err(e);
    }

    // Load reel + source video info.
    let (source_raw, start_sec, end_sec, hook_overlay, words) = {
        let c = app.db.conn();
        let row: Option<(Option<String>, Option<f64>, Option<f64>, String, Option<String>)> = c
            .query_row(
                "SELECT v.source_url_or_path, r.start_sec, r.end_sec, r.hook_text, r.source_video_id
                 FROM content_reels r
                 LEFT JOIN content_videos v ON v.id = r.source_video_id
                 WHERE r.id = ?1",
                [&reel_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some((src, start, end, hook, video_id)) = row else {
            return Err(format!("Reel {reel_id} not found"));
        };
        // With the voice's word timings, a cut never falls in the middle of a word.
        let words = video_id.as_deref().and_then(|v| crate::voice::video_words(&c, v));
        let (start, end) = match &words {
            Some(w) => crate::voice::snap_cut(w, start, end),
            None => (start, end),
        };
        let src = job.payload["sourcePath"]
            .as_str()
            .map(String::from)
            .or(src)
            .unwrap_or_default();
        let overlay = if job.payload["burnHook"].as_bool().unwrap_or(false) {
            Some(hook).filter(|h| !h.trim().is_empty())
        } else {
            job.payload["overlayText"].as_str().map(String::from)
        };
        (src, start, end, overlay, words)
    };

    let source_path = match resolve_source_path(app, &source_raw) {
        Ok(p) => p,
        Err(e) => {
            mark_reel_failed(app, &reel_id);
            return Err(e);
        }
    };

    let audio_track_path = job.payload["audioTrack"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| resolve_source_path(app, s).ok());

    let tmp = TempDirGuard::create(&app.cfg.data_dir, &job.id)?;
    let tmp_mp4 = tmp.path.join("reel.mp4");
    let tmp_jpg = tmp.path.join("thumb.jpg");

    let mut captions_note = None;
    let subtitles_path = if job.payload["burnCaptions"].as_bool().unwrap_or(false) {
        match words.as_deref() {
            None => {
                captions_note = Some("No word timings for this video yet (voice_transcribe with videoId); rendered without captions.");
                None
            }
            Some(_) if !subtitles_available() => {
                captions_note = Some("This ffmpeg has no subtitles filter (libass); rendered without captions.");
                None
            }
            Some(w) => {
                let from = start_sec.unwrap_or(0.0);
                let cut = crate::voice::window(w, from, end_sec.unwrap_or(f64::MAX));
                let srt = crate::voice::srt(&crate::voice::cues(&cut, crate::voice::CueOpts::CAPTIONS), 0.0, 18);
                let file = tmp.path.join("captions.srt");
                std::fs::write(&file, srt).ok().map(|_| file)
            }
        }
    } else {
        None
    };

    let spec = RenderSpec {
        source_path,
        start_sec,
        end_sec,
        hook_overlay,
        audio_track_path,
        audio_volume: job.payload["audioVolume"].as_f64().unwrap_or(0.2),
        subtitles_path,
    };

    // The owner sees this render in the sub-agents list, with frames and time left.
    let meta = crate::video_qa::probe_video(&spec.source_path).await.ok();
    let fps = meta.as_ref().map(|m| m.fps).filter(|f| *f > 1.0).unwrap_or(30.0);
    let length = match (start_sec, end_sec) {
        (s, Some(e)) => (e - s.unwrap_or(0.0)).max(0.1),
        (s, None) => meta.as_ref().map(|m| (m.duration_sec - s.unwrap_or(0.0)).max(0.1)).unwrap_or(60.0),
    };
    let total_frames = ((length * fps).round() as u64).max(1);
    let owner = job.payload["botId"]
        .as_str()
        .map(String::from)
        .or_else(|| app.db.bots().into_iter().find(|b| b.primary).map(|b| b.id))
        .unwrap_or_default();
    let track = crate::agents::Tracked::new(app, &owner, "render", "Reel render");
    track.step("Rendering the reel");
    let ff_args = build_ffmpeg_args(&spec, &tmp_mp4);
    let rendered = run_capped_ffmpeg_tracked(&ff_args, |p| {
        let done = ((p.seconds * fps).round() as u64).max(p.frame).min(total_frames);
        track.progress(done, total_frames, "frames", done as f64 / total_frames as f64);
    })
    .await;
    track.step("Making the thumbnail");
    if let Err(e) = rendered {
        mark_reel_failed(app, &reel_id);
        return Err(e);
    }

    // Generate thumbnail from rendered reel.
    let thumb_args = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-ss".into(),
        "0.5".into(),
        "-i".into(),
        tmp_mp4.to_string_lossy().into_owned(),
        "-vframes".into(),
        "1".into(),
        "-vf".into(),
        "scale=540:-1".into(),
        "-threads".into(),
        "2".into(),
        tmp_jpg.to_string_lossy().into_owned(),
    ];
    let has_thumb = run_capped_ffmpeg(&thumb_args).await.is_ok() && tmp_jpg.exists();

    let final_mp4 = reels_dir.join(format!("{reel_id}.mp4"));
    let final_jpg = reels_dir.join(format!("{reel_id}.jpg"));
    std::fs::copy(&tmp_mp4, &final_mp4).map_err(|e| format!("Cannot save rendered reel: {e}"))?;
    let thumb_rel = if has_thumb && std::fs::copy(&tmp_jpg, &final_jpg).is_ok() {
        Some(format!("media/reels/{reel_id}.jpg"))
    } else {
        None
    };
    let out_rel = format!("media/reels/{reel_id}.mp4");
    let dur = match (start_sec, end_sec) {
        (Some(s), Some(e)) if e > s => Some(e - s),
        _ => None,
    };

    {
        let c = app.db.conn();
        let _ = c.execute(
            "UPDATE content_reels
             SET output_path = ?1, thumbnail_path = ?2, duration_sec = COALESCE(?3, duration_sec),
                 status = 'ready', updated_at = ?4
             WHERE id = ?5",
            params![out_rel, thumb_rel, dur, now(), reel_id],
        );
    }
    app.send(json!({ "type": "workspace", "area": "content" }));

    Ok(json!({
        "reelId": reel_id,
        "outputPath": out_rel,
        "thumbnailPath": thumb_rel,
        "startSec": start_sec,
        "endSec": end_sec,
        "captions": captions_note.unwrap_or(if spec.subtitles_path.is_some() { "burned" } else { "none" }),
    }))
}

fn mark_reel_failed(app: &AppState, reel_id: &str) {
    let c = app.db.conn();
    let _ = c.execute(
        "UPDATE content_reels SET status = 'failed', updated_at = ?1 WHERE id = ?2",
        params![now(), reel_id],
    );
    drop(c);
    app.send(json!({ "type": "workspace", "area": "content" }));
}

/// Opt-in retention cleanup helper: finds published reels older than `retention_days` (default 14)
/// and removes their rendered files only when `dry_run == false`. Never runs automatically.
pub fn cleanup_published_reels(
    c: &Connection,
    data_dir: &Path,
    retention_days: i64,
    dry_run: bool,
) -> Result<Value, String> {
    let days = retention_days.max(1);
    let cutoff = now() - days * 86_400_000;
    let mut s = c
        .prepare(
            "SELECT id, output_path, thumbnail_path FROM content_reels
             WHERE status = 'published' AND updated_at < ?1 AND output_path IS NOT NULL
             AND output_path NOT LIKE '/outputs/%' AND output_path NOT LIKE '/workspace/%'", // a bot's own files are not renders
        )
        .map_err(|e| e.to_string())?;
    let rows: Vec<(String, String, Option<String>)> = s
        .query_map([cutoff], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .collect();
    drop(s);

    let mut removed = Vec::new();
    for (id, out_path, thumb_path) in &rows {
        if !dry_run {
            let full_out = data_dir.join(out_path);
            if full_out.exists() {
                let _ = std::fs::remove_file(&full_out);
            }
            if let Some(tp) = thumb_path {
                let full_thumb = data_dir.join(tp);
                if full_thumb.exists() {
                    let _ = std::fs::remove_file(&full_thumb);
                }
            }
            let _ = c.execute(
                "UPDATE content_reels SET output_path = NULL, thumbnail_path = NULL, updated_at = ?1 WHERE id = ?2",
                params![now(), id],
            );
        }
        removed.push(id.clone());
    }

    Ok(json!({
        "dryRun": dry_run,
        "retentionDays": days,
        "matched": removed.len(),
        "reelIds": removed,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_posix_df_output() {
        let sample = "Filesystem 1B-blocks Used Available Capacity Mounted on\n/dev/sda1 100000000000 40000000000 60000000000 40% /\n";
        assert_eq!(parse_df_available_bytes(sample), Some(60_000_000_000));
    }

    #[test]
    fn disk_guard_enforces_threshold() {
        let tmp = std::env::temp_dir();
        assert!(check_disk_guard(&tmp, 1).is_ok());
        let err = check_disk_guard(&tmp, u64::MAX).unwrap_err();
        assert!(err.contains("Render deferred"));
    }

    #[test]
    fn builds_ffmpeg_args_with_trim_crop_and_hook() {
        let spec = RenderSpec {
            source_path: PathBuf::from("/tmp/long.mp4"),
            start_sec: Some(12.5),
            end_sec: Some(42.5),
            hook_overlay: Some("POV: Saamne wali dukaan online chali gayi".into()),
            audio_track_path: None,
            audio_volume: 0.2,
            subtitles_path: None,
        };
        let args = build_ffmpeg_args(&spec, Path::new("/tmp/out.mp4"));
        assert!(args.contains(&"-ss".to_string()));
        assert!(args.contains(&"12.500".to_string()));
        assert!(args.contains(&"-t".to_string()));
        assert!(args.contains(&"30.000".to_string()));
        assert!(args.contains(&"-threads".to_string()));
        assert!(args.contains(&"2".to_string()));
        let vf = args.iter().find(|a| a.contains("crop=1080:1920")).unwrap();
        assert!(vf.contains("drawtext=text='POV\\: Saamne wali dukaan online chali gayi'"));
    }

    #[test]
    fn burns_word_timed_captions_after_the_hook() {
        let spec = RenderSpec {
            source_path: PathBuf::from("/tmp/long.mp4"),
            start_sec: None,
            end_sec: None,
            hook_overlay: Some("Hook".into()),
            audio_track_path: None,
            audio_volume: 0.2,
            subtitles_path: Some(PathBuf::from("/data/media/tmp/job1/captions.srt")),
        };
        let args = build_ffmpeg_args(&spec, Path::new("/tmp/out.mp4"));
        let vf = args.iter().find(|a| a.contains("crop=1080:1920")).unwrap();
        assert!(vf.contains(",subtitles=filename='/data/media/tmp/job1/captions.srt':force_style="));
        assert!(vf.find("drawtext").unwrap() < vf.find("subtitles").unwrap());
        assert_eq!(subtitles_filter(Path::new("/x/it's.srt")), None);
        assert!(subtitles_filter(Path::new("C:/a.srt")).unwrap().contains("C\\:/a.srt"));
    }

    #[test]
    fn wraps_capped_command_with_fallback() {
        let ff = vec!["-y".into(), "-i".into(), "in.mp4".into()];
        let (p1, a1) = wrap_capped_command(&ff, true, true, true);
        assert_eq!(p1, "systemd-run");
        assert!(a1.contains(&"CPUQuota=200%".to_string()));
        assert!(a1.contains(&"MemoryMax=2G".to_string()));
        assert!(a1.contains(&"nice".to_string()));
        assert!(a1.contains(&"ionice".to_string()));

        let (p2, a2) = wrap_capped_command(&ff, false, true, true);
        assert_eq!(p2, "nice");
        assert_eq!(a2[0], "-n");
        assert_eq!(a2[1], "19");
        assert_eq!(a2[2], "ionice");
    }

    #[test]
    fn temp_dir_guard_cleans_up_on_drop() {
        let base = std::env::temp_dir().join(format!("zev-render-test-{}", crate::short_id()));
        let path = {
            let guard = TempDirGuard::create(&base, "job-123").unwrap();
            assert!(guard.path.exists());
            std::fs::write(guard.path.join("a.tmp"), b"hi").unwrap();
            guard.path.clone()
        };
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
