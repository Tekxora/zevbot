//! Screen recordings a Bot makes of its own screen, for tutorials and product videos.
//!
//! The Bot starts a recording, drives the browser through the walkthrough, then stops it. The
//! video lands in the Bot's /outputs/recordings, so it can cut, zoom and title it with ffmpeg
//! before sharing the finished video. Sign-in steps are never recorded: the login tools refuse
//! to run while a recording is on, so the Bot signs in first and records after.
use crate::AppState;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::Mutex;

/// The longest recording; ffmpeg ends it by itself at this length.
pub const MAX_SECONDS: u64 = 600;

/// What a login tool says while a recording is on.
pub const NO_LOGIN_WHILE_RECORDING: &str =
    "A screen recording is on. Stop it first (record_screen stop), sign in, then start a new recording: sign-in screens are never recorded.";

#[derive(Default)]
pub struct Recordings(Mutex<HashMap<String, Recording>>);

#[derive(Debug, Clone)]
pub struct RecordedError {
    pub at_sec: f64,
    pub kind: String,
    pub url: Option<String>,
    pub detail: String,
}

impl RecordedError {
    pub fn to_json(&self) -> Value {
        json!({
            "atSec": (self.at_sec * 100.0).round() / 100.0,
            "kind": self.kind,
            "url": self.url,
            "detail": self.detail,
        })
    }
}

#[derive(Debug, Clone)]
pub struct RecordedAction {
    pub started_at_sec: f64,
    pub at_sec: f64,
    pub operation: String,
    pub summary: String,
    pub url: Option<String>,
}

impl RecordedAction {
    pub fn to_json(&self) -> Value {
        json!({
            "startedAtSec": (self.started_at_sec * 100.0).round() / 100.0,
            "atSec": (self.at_sec * 100.0).round() / 100.0,
            "operation": self.operation,
            "summary": self.summary,
            "url": self.url,
        })
    }
    pub fn is_visible_ui_action(&self) -> bool {
        !matches!(
            self.operation.as_str(),
            "snapshot" | "screenshot" | "tabs" | "wait"
        )
    }
}

/// Detects common 404 / 500 / application error page signatures in a browser snapshot or message.
pub fn detect_page_error(text: &str) -> Option<&'static str> {
    let low = text.to_ascii_lowercase();
    const PATTERNS: [(&str, &str); 10] = [
        ("this page does not exist", "404: This page does not exist"),
        ("page not found", "404: Page not found"),
        ("404 not found", "404 Not Found"),
        ("heading \"404\"", "404 error page"),
        ("500 internal server error", "500 Internal Server Error"),
        ("application error", "Application error page"),
        ("something went wrong", "Application error (Something went wrong)"),
        ("err_connection_refused", "Connection refused"),
        ("err_name_not_resolved", "DNS resolution failed"),
        ("access denied", "Access denied page"),
    ];
    for (needle, label) in PATTERNS {
        if low.contains(needle) {
            return Some(label);
        }
    }
    None
}

/// Checks whether a finished screen recording is significantly longer than its target slot.
pub fn check_recording_duration_warning(actual_sec: f64, target_sec: Option<f64>) -> Option<String> {
    if let Some(t) = target_sec.filter(|v| *v > 0.0) {
        if actual_sec > t * 2.5 && actual_sec > 18.0 {
            return Some(format!(
                "Recording is {actual_sec:.1}s (>2.5x target {t:.1}s). Keep UI recordings tight (8-15s) and start the key action (typing, scrolling, clicking) within the first 1-2s."
            ));
        }
    } else if actual_sec > 28.0 {
        return Some(format!(
            "Recording is {actual_sec:.1}s — long for a single UI beat. Keep UI clips tight (8-15s) and start the key action within the first 1-2s."
        ));
    }
    None
}

struct Recording {
    child: Child,
    stdin: Option<ChildStdin>,
    /// Private file ffmpeg writes; copied into the Bot's /outputs when the recording stops.
    file: PathBuf,
    name: String,
    started: Instant,
    target_duration_sec: Option<f64>,
    errors: Vec<RecordedError>,
    actions: Vec<RecordedAction>,
}

/// ffmpeg arguments for recording an X display to a fragmented MP4: the file plays and edits
/// even if ffmpeg is killed before it finishes.
pub fn ffmpeg_args(display: &str, out: &Path, max_seconds: u64) -> Vec<String> {
    let mut args: Vec<String> = [
        "-nostdin", "-hide_banner", "-loglevel", "error", "-f", "x11grab", "-draw_mouse", "1", "-framerate", "30", "-i",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    args.push(display.to_string());
    args.extend(
        [
            "-t", &max_seconds.to_string(), "-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p",
            "-movflags", "+frag_keyframe+empty_moov+default_base_moof", "-n",
        ]
        .iter()
        .map(|s| s.to_string()),
    );
    args.push(out.display().to_string());
    // -nostdin would stop the "q" key that ends the recording cleanly.
    args.retain(|a| a != "-nostdin");
    args
}

/// A safe file name for a recording: letters, digits, dash and underscore, at most 60 chars.
pub fn file_name(requested: Option<&str>) -> String {
    let stem: String = requested
        .unwrap_or("")
        .trim()
        .trim_end_matches(".mp4")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .take(60)
        .collect();
    let stem = stem.trim_matches('-');
    if stem.is_empty() {
        format!("recording-{}.mp4", crate::short_id())
    } else {
        format!("{stem}-{}.mp4", crate::short_id())
    }
}

impl Recordings {
    pub async fn active(&self, bot: &str) -> bool {
        // On until stopped, even after ffmpeg reached the time limit: stop collects the file.
        self.0.lock().await.contains_key(bot)
    }

    /// Tracks browser errors or 404/500 error pages encountered while a screen recording is active.
    /// Returns a warning object if an error was recorded at the current elapsed timestamp.
    pub async fn note_browser_event(
        &self,
        bot: &str,
        url: Option<&str>,
        text: &str,
        is_op_error: bool,
    ) -> Option<Value> {
        let mut all = self.0.lock().await;
        let rec = all.get_mut(bot)?;
        let at_sec = rec.started.elapsed().as_secs_f64();
        let detected = if is_op_error {
            Some(("browser_error", text.chars().take(160).collect::<String>()))
        } else {
            detect_page_error(text).map(|label| ("error_page", label.to_string()))
        };
        let (kind, detail) = detected?;
        let ev = RecordedError {
            at_sec,
            kind: kind.into(),
            url: url.map(String::from),
            detail,
        };
        let out = ev.to_json();
        rec.errors.push(ev);
        Some(out)
    }

    /// Logs a browser action with its exact elapsed timestamp so the editor knows when
    /// clicks, typing, scrolling, or route changes actually happened in the recording.
    pub async fn note_browser_action(
        &self,
        bot: &str,
        operation: &str,
        summary: &str,
        url: Option<&str>,
        duration_ms: u64,
    ) {
        let mut all = self.0.lock().await;
        let Some(rec) = all.get_mut(bot) else {
            return;
        };
        if rec.actions.len() >= 60 {
            return;
        }
        let at_sec = rec.started.elapsed().as_secs_f64();
        let started_at_sec = (at_sec - (duration_ms as f64 / 1000.0)).max(0.0);
        rec.actions.push(RecordedAction {
            started_at_sec,
            at_sec,
            operation: operation.to_string(),
            summary: summary.chars().take(120).collect(),
            url: url.map(String::from),
        });
    }

    /// Starts ffmpeg on `display`. One recording per Bot at a time.
    pub async fn start(&self, app: &AppState, bot: &str, display: &str, requested: Option<&str>, target_duration_sec: Option<f64>) -> Result<Value, String> {
        let mut all = self.0.lock().await;
        if all.contains_key(bot) {
            return Err("A recording is already on. Stop it first.".into());
        }
        // Ensure Chrome crash-restore flag is cleared before recording starts.
        crate::screen::sanitize_chrome_profile(&app.bot_dir(bot).join("browser"));
        let dir = app.cfg.data_dir.join("recordings").join(bot);
        tokio::fs::create_dir_all(&dir).await.map_err(|_| "Cannot open recording folder")?;
        let name = file_name(requested);
        let file = dir.join(&name);
        let mut child = Command::new("ffmpeg")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .args(ffmpeg_args(display, &file, MAX_SECONDS))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| "ffmpeg is not installed on the server")?;
        // A display that doesn't exist makes ffmpeg quit at once.
        tokio::time::sleep(Duration::from_millis(700)).await;
        if !matches!(child.try_wait(), Ok(None)) {
            let _ = tokio::fs::remove_file(&file).await;
            return Err("Screen recording failed to start".into());
        }
        let stdin = child.stdin.take();
        all.insert(bot.to_string(), Recording { child, stdin, file, name: name.clone(), started: Instant::now(), target_duration_sec, errors: Vec::new(), actions: Vec::new() });
        Ok(json!({
            "recording": true,
            "maxSeconds": MAX_SECONDS,
            "targetDurationSec": target_duration_sec,
            "next": "Start the key UI action within 1-2s and keep the clip tight (8-15s). For inner scrollable containers and iframes, use browser scroll WITH ref (scrollintoview) instead of bare scroll down. Then call record_screen stop."
        }))
    }

    /// Stops the Bot's recording and puts the video in its /outputs/recordings.
    pub async fn stop(&self, app: &AppState, bot: &str) -> Result<Value, String> {
        let Some(mut r) = self.0.lock().await.remove(bot) else {
            return Err("No recording is on".into());
        };
        if let Some(mut stdin) = r.stdin.take() {
            let _ = stdin.write_all(b"q").await;
            let _ = stdin.flush().await;
        }
        if tokio::time::timeout(Duration::from_secs(15), r.child.wait()).await.is_err() {
            let _ = r.child.kill().await;
        }
        let seconds = r.started.elapsed().as_secs().min(MAX_SECONDS);
        let size = tokio::fs::metadata(&r.file).await.map(|m| m.len()).unwrap_or(0);
        if size == 0 {
            let _ = tokio::fs::remove_file(&r.file).await;
            return Err("The recording is empty".into());
        }
        let target = format!("recordings/{}", r.name);
        let copied = crate::broker_files::copy_into_scratch(app, bot, &target, &r.file);
        let _ = tokio::fs::remove_file(&r.file).await;
        copied?;

        let host_video = crate::broker_files::scratch_root(app, bot).join(&target);
        let stem = r.name.trim_end_matches(".mp4");
        let preview_rel = format!("screenshots/rec-{stem}.jpg");
        let preview_host = crate::broker_files::scratch_root(app, bot).join(&preview_rel);
        let start_frame_rel = format!("screenshots/rec-start-{stem}.jpg");
        let start_frame_host = crate::broker_files::scratch_root(app, bot).join(&start_frame_rel);
        let recorded_errors: Vec<Value> = r.errors.iter().map(RecordedError::to_json).collect();
        let recorded_actions: Vec<Value> = r.actions.iter().map(RecordedAction::to_json).collect();
        let first_action_sec: Option<f64> = r
            .actions
            .iter()
            .find(|a| a.is_visible_ui_action())
            .map(|a| (a.started_at_sec * 100.0).round() / 100.0);
        let ((health, duration_sec, static_segments, blank_frames, preview_ok), start_frame_ok) = tokio::join!(
            crate::video_qa::inspect_recording_clip(&host_video, &preview_host, &recorded_errors),
            async {
                if let Some(parent) = start_frame_host.parent() {
                    let _ = tokio::fs::create_dir_all(parent).await;
                }
                Command::new("ffmpeg")
                    .args(["-nostdin", "-v", "error", "-y", "-ss", "0.5", "-i"])
                    .arg(&host_video)
                    .args(["-frames:v", "1", "-q:v", "2"])
                    .arg(&start_frame_host)
                    .output()
                    .await
                    .is_ok_and(|o| o.status.success() && start_frame_host.is_file())
            }
        );
        let preview_sheet = preview_ok.then(|| format!("/outputs/{preview_rel}"));
        let start_frame_path = start_frame_ok.then(|| format!("/outputs/{start_frame_rel}"));
        let has_errors = !recorded_errors.is_empty();
        let video_display = format!("/outputs/{target}");
        let meta_rec = crate::video_qa::RecordingMetaRecord {
            video_path: video_display.clone(),
            bot_id: bot.to_string(),
            duration_sec: if duration_sec > 0.0 { duration_sec } else { seconds as f64 },
            has_errors,
            errors: recorded_errors.clone(),
            actions: recorded_actions.clone(),
            static_segments: static_segments.clone(),
            blank_frames: blank_frames.clone(),
            preview_sheet: preview_sheet.clone(),
            created_at: crate::db::now(),
        };
        let _ = crate::video_qa::save_recording_meta(&app.db.conn(), &meta_rec);

        let actual_dur = if duration_sec > 0.0 { duration_sec } else { seconds as f64 };
        let duration_warning = check_recording_duration_warning(actual_dur, r.target_duration_sec);
        let next = if has_errors {
            "WARNING: Error page(s) or browser failure(s) were recorded in this clip! Do NOT use the flagged error timestamps in your edit — navigate to the working route first and re-record cleanly.".to_string()
        } else if let Some(first_act) = first_action_sec.filter(|t| *t > 3.0) {
            format!("First live UI action happened at {first_act:.1}s (see action_timeline). Set srcStartSec near {:.1}s-{first_act:.1}s instead of 0.5s so your edit starts on the live action, not idle pre-action screen.", (first_act - 0.8).max(0.0))
        } else if duration_warning.is_some() {
            "Review preview_sheet, action_timeline, and duration_warning. Prefer tight 8-15s clips where the key action starts within 1-2s; assemble with video_assemble, run video_inspect, then share.".to_string()
        } else {
            "Review preview_sheet and action_timeline to pick exact srcStartSec timestamps, assemble cleanly with video_assemble (synced to voice_timings), run video_inspect, then share.".to_string()
        };
        Ok(json!({
            "video": video_display,
            "seconds": seconds,
            "bytes": size,
            "health": health,
            "has_errors": has_errors,
            "detected_page_errors": recorded_errors,
            "action_timeline": recorded_actions,
            "first_action_sec": first_action_sec,
            "static_segments": static_segments,
            "blank_or_washed_frames": blank_frames,
            "duration_warning": duration_warning,
            "preview_sheet": preview_sheet,
            "startFramePath": start_frame_path,
            "next": next,
        }))
    }

    /// Ends a recording left on when the run ends; the file still goes to /outputs.
    pub async fn finish(&self, app: &AppState, bot: &str) {
        if self.0.lock().await.contains_key(bot) {
            let _ = self.stop(app, bot).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        db::Db,
        runner::{App, Config},
    };

    fn fixture() -> (AppState, String) {
        let dir = std::env::temp_dir().join(format!("zev-recording-{}", crate::short_id()));
        let db = Db::open(Path::new(":memory:")).unwrap();
        let bot = db.create_bot("Video Editor", "#abcdef", "orb", "pi", None, false);
        let cfg = Config {
            data_dir: dir.join("private"),
            workspace: dir.join("work"),
            user_name: "Owner".into(),
            bin_dir: dir.join("bin"),
            api_url: "http://localhost".into(),
            bot_token: "test-token".into(),
            run_timeout: Duration::from_secs(60),
            default_harness: "pi".into(),
        };
        (App::new(db, cfg, None), bot.id)
    }

    #[test]
    fn recordings_are_fragmented_mp4_that_stop_on_q_and_never_overwrite() {
        let args = ffmpeg_args(":101", Path::new("/data/recordings/b/a.mp4"), 600);
        let joined = args.join(" ");
        assert!(!args.contains(&"-nostdin".to_string()), "q on stdin must stop the recording");
        assert!(joined.contains("-f x11grab -draw_mouse 1 -framerate 30 -i :101"));
        assert!(joined.contains("-t 600"));
        assert!(joined.contains("+frag_keyframe+empty_moov"));
        assert_eq!(args.iter().rev().nth(1).map(String::as_str), Some("-n"));
        assert_eq!(args.last().map(String::as_str), Some("/data/recordings/b/a.mp4"));
    }

    #[test]
    fn recording_names_are_safe_and_unique() {
        let n = file_name(Some("../Acme dashboard tour.mp4"));
        assert!(n.starts_with("Acme-dashboard-tour-"), "{n}");
        assert!(n.ends_with(".mp4") && !n.contains('/') && !n.contains(".."));
        assert!(file_name(None).starts_with("recording-"));
        assert_ne!(file_name(Some("a")), file_name(Some("a")));
    }

    #[test]
    fn detects_404_and_error_pages_in_browser_snapshots() {
        assert!(detect_page_error("- heading \"This page does not exist\" [level=1]").is_some());
        assert!(detect_page_error("Error: 500 Internal Server Error").is_some());
        assert!(detect_page_error("- heading \"Billing\" [level=1]\nPro $15.99/mo").is_none());
    }

    /// A real recording of a virtual display, when Xvfb and ffmpeg are installed.
    #[tokio::test]
    async fn a_recording_of_a_real_display_lands_in_outputs_and_plays() {
        if !crate::screen::on_path("Xvfb") || !crate::screen::on_path("ffmpeg") || !crate::screen::on_path("ffprobe") {
            return;
        }
        let display = ":187";
        let mut x = Command::new("Xvfb")
            .args([display, "-screen", "0", "640x360x24", "-nolisten", "tcp"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        tokio::time::sleep(Duration::from_millis(800)).await;
        let (app, bot) = fixture();
        let rec = Recordings::default();
        rec.start(&app, &bot, display, Some("tour"), Some(10.0)).await.unwrap();
        assert!(rec.active(&bot).await);
        assert!(rec.start(&app, &bot, display, None, None).await.is_err(), "one recording at a time");
        tokio::time::sleep(Duration::from_secs(2)).await;
        let v = rec.stop(&app, &bot).await.unwrap();
        assert!(!rec.active(&bot).await);
        let video = v["video"].as_str().unwrap();
        assert!(video.starts_with("/outputs/recordings/tour-") && video.ends_with(".mp4"), "{v}");
        let host = app.cfg.data_dir.join("outputs").join(&bot).join(video.trim_start_matches("/outputs/"));
        let probe = std::process::Command::new("ffprobe")
            .args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"])
            .arg(&host)
            .output()
            .unwrap();
        let seconds: f64 = String::from_utf8_lossy(&probe.stdout).trim().parse().unwrap_or(0.0);
        assert!(seconds > 1.0, "a playable video of about 2 s, got {seconds}");
        assert!(rec.stop(&app, &bot).await.is_err());
        let _ = x.kill().await;
    }

    #[test]
    fn warns_when_recording_is_overly_long_for_slot() {
        assert!(check_recording_duration_warning(10.0, Some(8.0)).is_none());
        let w = check_recording_duration_warning(43.0, Some(8.0)).unwrap();
        assert!(w.contains("43.0s") && w.contains("8.0s"), "{w}");
        assert!(check_recording_duration_warning(35.0, None).is_some());
        assert!(check_recording_duration_warning(12.0, None).is_none());
    }
}
