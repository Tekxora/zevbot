//! Pixel-level visual checks for assembled commercials and screen recordings.
//!
//! These catch defects that metadata-only advisories missed in earlier rebuilds:
//! - UI text / prompt inputs sliced at the bottom edge of the page area (e.g. a chat input),
//! - typed prompt text that appears all at once instead of progressing character by character,
//! - a screen that jumps back to an earlier view (e.g. step 1 of a sign-up shown again
//!   after step 2).
//!
//! All findings are advisories (warnings). They never block the bot from continuing work, and the
//! user's brief can always override them.

use std::path::Path;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

#[derive(Debug, Clone)]
pub struct SampledFrame {
    pub at_sec: f64,
    pub w: usize,
    pub h: usize,
    /// RGB24 pixels, row-major.
    pub rgb: Vec<u8>,
}

impl SampledFrame {
    #[inline]
    fn px(&self, x: usize, y: usize) -> (i32, i32, i32) {
        let i = (y * self.w + x) * 3;
        (self.rgb[i] as i32, self.rgb[i + 1] as i32, self.rgb[i + 2] as i32)
    }
    #[inline]
    fn lum(&self, x: usize, y: usize) -> i32 {
        let (r, g, b) = self.px(x, y);
        (r * 299 + g * 587 + b * 114) / 1000
    }
}

/// Largest RGB frame kept in botd at once. 4K is ~24 MiB; bigger sources are scaled down.
const MAX_FRAME_BYTES: usize = 48 * 1024 * 1024;
/// Jump-back keeps one small signature per sampled frame. Caps a multi-hour scan.
const MAX_JUMP_SAMPLES: usize = 24_000;

fn even_dim(n: usize) -> usize {
    n.max(2) & !1
}

/// Native size, or a smaller even size when one RGB frame would exceed `MAX_FRAME_BYTES`.
fn fit_frame_size(w: usize, h: usize) -> (usize, usize, bool) {
    let bytes = w.saturating_mul(h).saturating_mul(3);
    if bytes <= MAX_FRAME_BYTES || w == 0 || h == 0 {
        return (w, h, false);
    }
    let scale = (MAX_FRAME_BYTES as f64 / bytes as f64).sqrt();
    let nw = even_dim(((w as f64) * scale).floor() as usize);
    let nh = even_dim(((h as f64) * scale).floor() as usize);
    (nw, nh, true)
}

/// Decodes `path` one RGB frame at a time. The callback must not keep the frame:
/// a 1080p sample is ~6 MiB, and holding every sample of a minutes-long video fills RAM.
pub async fn for_each_frame<F>(
    path: &Path,
    fps: f64,
    scale: Option<(usize, usize)>,
    start_sec: Option<f64>,
    duration_sec: Option<f64>,
    mut on_frame: F,
) -> Result<usize, String>
where
    F: FnMut(SampledFrame) -> bool,
{
    if !(fps.is_finite() && fps > 0.0) {
        return Err("invalid sample rate".into());
    }
    let (w, h, scaled) = match scale {
        Some((sw, sh)) => {
            let (fw, fh, fit) = fit_frame_size(sw, sh);
            (fw, fh, fit || (fw, fh) != (sw, sh))
        }
        None => {
            let meta = crate::video_qa::probe_video(path).await?;
            fit_frame_size(meta.width as usize, meta.height as usize)
        }
    };
    if w == 0 || h == 0 {
        return Err("empty frame size".into());
    }
    let frame_len = w.saturating_mul(h).saturating_mul(3);
    if frame_len == 0 || frame_len > MAX_FRAME_BYTES {
        return Err("decoded frame is too large".into());
    }
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-nostdin", "-v", "error"]);
    if let Some(s) = start_sec {
        cmd.args(["-ss", &format!("{:.3}", s.max(0.0))]);
    }
    cmd.arg("-i").arg(path);
    if let Some(d) = duration_sec {
        cmd.args(["-t", &format!("{:.3}", d.max(0.05))]);
    }
    let vf = if scale.is_some() || scaled {
        format!("fps={fps},scale={w}:{h}:flags=area")
    } else {
        format!("fps={fps}")
    };
    cmd.args(["-vf", &vf, "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]);
    cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| format!("ffmpeg spawn failed: {e}"))?;
    let mut out = child.stdout.take().ok_or("no ffmpeg stdout")?;
    let offset = start_sec.unwrap_or(0.0).max(0.0);
    let mut count = 0usize;
    loop {
        let mut buf = vec![0u8; frame_len];
        let mut read = 0usize;
        while read < frame_len {
            match out.read(&mut buf[read..]).await {
                Ok(0) => break,
                Ok(n) => read += n,
                Err(e) => {
                    let _ = child.kill().await;
                    return Err(format!("ffmpeg read failed: {e}"));
                }
            }
        }
        if read < frame_len {
            break;
        }
        let keep_going = on_frame(SampledFrame {
            at_sec: offset + (count as f64) / fps,
            w,
            h,
            rgb: buf,
        });
        count += 1;
        if !keep_going {
            let _ = child.kill().await;
            break;
        }
    }
    let _ = child.wait().await;
    Ok(count)
}

fn compress_runs(times: &[f64], max_gap: f64) -> Vec<(f64, f64)> {
    let mut runs: Vec<(f64, f64)> = Vec::new();
    for &t in times {
        if let Some(last) = runs.last_mut() {
            if t - last.1 <= max_gap {
                last.1 = t;
                continue;
            }
        }
        runs.push((t, t));
    }
    runs
}

/// Detects light-background UI text (or an input box) sliced by the bottom edge of the page area.
///
/// chrome_1to1 places the page between thin ambient margins; a centre-anchored zoom or a recording
/// whose input sits below the viewport cuts the page bottom, leaving glyph fragments that end
/// abruptly at a horizontal seam followed by a smooth margin. Returns the seam row when flagged.
pub fn bottom_text_cut(f: &SampledFrame) -> Option<usize> {
    let (w, h) = (f.w, f.h);
    if w < 200 || h < 200 {
        return None;
    }
    let x0 = w / 10;
    let x1 = w - w / 10;
    let n = (x1 - x0) as f64;
    let mut hd = vec![0f64; h];
    for y in 0..h {
        let mut s = 0f64;
        for x in x0 + 1..x1 {
            s += (f.lum(x, y) - f.lum(x - 1, y)).abs() as f64;
        }
        hd[y] = s / n;
    }
    let mut vg = vec![0f64; h];
    for y in 0..h - 1 {
        let mut s = 0f64;
        for x in x0..x1 {
            s += (f.lum(x, y + 1) - f.lum(x, y)).abs() as f64;
        }
        vg[y] = s / n;
    }
    let scale = h as f64 / 1080.0;
    let band = ((110.0 * scale) as usize).max(20);
    let look = ((5.0 * scale) as usize).max(2);
    let mut seam = None;
    for s in h.saturating_sub(band)..h.saturating_sub(look + 3) {
        let below_smooth = hd[s + 3..(s + 3 + look).min(h)].iter().cloned().fold(0.0, f64::max) < 0.6;
        if vg[s] > 4.0 && below_smooth {
            seam = Some(s);
        }
    }
    let seam = seam?;
    let up = ((4.0 * scale) as usize).max(2);
    let lo = seam.saturating_sub(up - 1);
    let above = hd[lo..=seam].iter().cloned().fold(0.0, f64::max);
    if above <= 3.0 {
        return None;
    }
    // Only flag light, low-saturation UI surfaces with dark text (prompt inputs, form fields).
    // Photo cards or thumbnails that continue below the fold are normal page scrolling.
    let blo = seam.saturating_sub(((7.0 * scale) as usize).max(3));
    let mut total = 0usize;
    let mut light = 0usize;
    let mut sat_sum = 0f64;
    for y in blo..=seam {
        for x in x0..x1 {
            let (r, g, b) = f.px(x, y);
            total += 1;
            if (r * 299 + g * 587 + b * 114) / 1000 > 230 {
                light += 1;
            }
            sat_sum += (r.max(g).max(b) - r.min(g).min(b)) as f64;
        }
    }
    if total == 0 {
        return None;
    }
    let light_frac = light as f64 / total as f64;
    let sat_mean = sat_sum / total as f64;
    if light_frac >= 0.85 && sat_mean <= 5.0 {
        Some(seam)
    } else {
        None
    }
}

/// Bottom-edge text cut on a recording's own frame bottom (no ambient margin below).
pub fn recording_bottom_text_cut(f: &SampledFrame) -> bool {
    let (w, h) = (f.w, f.h);
    if w < 200 || h < 100 {
        return false;
    }
    let x0 = w / 10;
    let x1 = w - w / 10;
    let rows = ((6.0 * h as f64 / 1080.0) as usize).max(3);
    let mut total = 0usize;
    let mut light = 0usize;
    let mut sat_sum = 0f64;
    let mut detail = 0f64;
    for y in h - rows..h {
        let mut s = 0f64;
        for x in x0 + 1..x1 {
            s += (f.lum(x, y) - f.lum(x - 1, y)).abs() as f64;
        }
        detail = detail.max(s / (x1 - x0 - 1) as f64);
        for x in x0..x1 {
            let (r, g, b) = f.px(x, y);
            total += 1;
            if (r * 299 + g * 587 + b * 114) / 1000 > 230 {
                light += 1;
            }
            sat_sum += (r.max(g).max(b) - r.min(g).min(b)) as f64;
        }
    }
    total > 0 && detail > 6.0 && (light as f64 / total as f64) >= 0.6 && sat_sum / total as f64 <= 6.0
}

/// Runs the bottom-cut check over an assembled video. Returns advisory strings.
pub async fn bottom_cut_advisories(path: &Path) -> Vec<String> {
    let fps = 4.0;
    let mut hits: Vec<f64> = Vec::new();
    if for_each_frame(path, fps, None, None, None, |f| {
        if bottom_text_cut(&f).is_some() {
            hits.push(f.at_sec);
        }
        true
    })
    .await
    .is_err()
    {
        return Vec::new();
    }
    compress_runs(&hits, 0.6)
        .into_iter()
        .filter(|(a, b)| b - a >= 0.2)
        .map(|(a, b)| {
            format!(
                "Bottom-cut advisory: light UI text/input is sliced at the bottom edge of the page area from {a:.2}s to {b:.2}s (glyph bottoms cut off, e.g. a prompt input box). Keep the input fully inside the recording (scroll/zoom the page so the whole box and its bottom border are visible) and avoid zoom/push-in that crops the bottom; then re-check these frames with video_inspect timestamps."
            )
        })
        .collect()
}

/// Checks a source recording for UI text cut by the very bottom of the recorded screen.
pub async fn recording_bottom_cut_advisory(path: &Path, display: &str, start: f64, dur: f64) -> Option<String> {
    let mut hits: Vec<f64> = Vec::new();
    for_each_frame(path, 2.0, None, Some(start), Some(dur), |f| {
        if recording_bottom_text_cut(&f) {
            hits.push(f.at_sec);
        }
        true
    })
    .await
    .ok()?;
    if hits.len() < 2 {
        return None;
    }
    Some(format!(
        "Recording bottom-cut advisory: {display} has light UI text touching the bottom edge of the recorded screen around {:.1}s..{:.1}s (e.g. an input box partly below the viewport). Scroll the panel so the whole input box is visible, or zoom the browser out, and re-record.",
        hits[0],
        hits[hits.len() - 1]
    ))
}

fn sig(f: &SampledFrame) -> Vec<u8> {
    f.rgb.iter().step_by(3).zip(f.rgb.iter().skip(1).step_by(3)).zip(f.rgb.iter().skip(2).step_by(3)).map(|((r, g), b)| ((*r as u32 * 299 + *g as u32 * 587 + *b as u32 * 114) / 1000) as u8).collect()
}

fn sig_dist(a: &[u8], b: &[u8]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 255.0;
    }
    a.iter().zip(b).map(|(x, y)| (*x as i32 - *y as i32).unsigned_abs() as u64).sum::<u64>() as f64 / a.len() as f64
}

/// Detects a screen that returns to an earlier view after a different view was shown in between
/// (A -> B -> A) within `max_gap_sec`. Returns (first run, middle, return run) time ranges.
pub fn screen_jump_backs(times: &[f64], sigs: &[Vec<u8>], max_gap_sec: f64) -> Vec<((f64, f64), (f64, f64), (f64, f64))> {
    if times.len() < 6 || times.len() != sigs.len() {
        return Vec::new();
    }
    // Assign states.
    let mut reps: Vec<Vec<u8>> = Vec::new();
    let mut state: Vec<usize> = Vec::with_capacity(sigs.len());
    for s in sigs {
        let mut found = None;
        for (i, r) in reps.iter().enumerate() {
            if sig_dist(s, r) < 1.6 {
                found = Some(i);
                break;
            }
        }
        match found {
            Some(i) => state.push(i),
            None => {
                reps.push(s.clone());
                state.push(reps.len() - 1);
            }
        }
    }
    // Runs of consecutive identical states.
    let mut runs: Vec<(usize, usize, usize)> = Vec::new(); // state, start idx, end idx
    for (i, &st) in state.iter().enumerate() {
        if let Some(last) = runs.last_mut() {
            if last.0 == st {
                last.2 = i;
                continue;
            }
        }
        runs.push((st, i, i));
    }
    let mut out = Vec::new();
    for (k, r) in runs.iter().enumerate() {
        // find an earlier run with same state, separated by at least one different run
        for j in (0..k).rev() {
            if runs[j].0 != r.0 || k - j < 2 {
                continue;
            }
            let gap = times[r.1] - times[runs[j].2];
            if gap > max_gap_sec {
                break;
            }
            let first_len = times[runs[j].2] - times[runs[j].1];
            let ret_len = times[r.2] - times[r.1];
            if first_len < 0.7 || ret_len < 0.7 {
                continue;
            }
            // Middle must contain a clearly different view that lasts >= 0.7s.
            let mid_ok = runs[j + 1..k].iter().any(|m| {
                times[m.2] - times[m.1] >= 0.7
                    && sig_dist(&reps[m.0], &reps[r.0]) > 3.0
            });
            if !mid_ok {
                continue;
            }
            let mid_start = times[runs[j].2 + 1];
            let mid_end = times[r.1.saturating_sub(1)];
            out.push((
                (times[runs[j].1], times[runs[j].2]),
                (mid_start, mid_end),
                (times[r.1], times[r.2]),
            ));
            break;
        }
    }
    out
}

pub async fn jump_back_advisories(path: &Path) -> Vec<String> {
    let mut times = Vec::new();
    let mut sigs = Vec::new();
    if for_each_frame(path, 4.0, Some((96, 54)), None, None, |f| {
        times.push(f.at_sec);
        sigs.push(sig(&f));
        times.len() < MAX_JUMP_SAMPLES
    })
    .await
    .is_err()
    {
        return Vec::new();
    }
    screen_jump_backs(&times, &sigs, 8.0)
        .into_iter()
        .map(|(a, m, r)| {
            format!(
                "Screen jump-back advisory: the view shown at {:.2}s..{:.2}s returns at {:.2}s..{:.2}s after a different screen ({:.2}s..{:.2}s). If this is a later step (e.g. step 2 of a sign-up), the segment probably starts before that step's screen appears — move srcStartSec to where the correct screen is visible, matching the VO words. Ignore only if the repeat is intentional.",
                a.0, a.1, r.0, r.1, m.0, m.1
            )
        })
        .collect()
}

/// Dark-pixel count of the lower band of a frame (where chat/prompt inputs usually sit).
fn lower_band_dark(f: &SampledFrame) -> usize {
    let (w, h) = (f.w, f.h);
    let y0 = h * 80 / 100;
    let x0 = w * 5 / 100;
    let mut c = 0usize;
    for y in y0..h {
        for x in x0..w {
            if f.lum(x, y) < 140 {
                c += 1;
            }
        }
    }
    c
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypingProfile {
    pub jumps: usize,
    pub first_text_sec: Option<f64>,
    pub empty_before: bool,
}

/// Analyses how text appears in the lower band: progressive typing shows several increasing
/// steps; pasted/hidden typing shows one jump from empty to the full text.
pub fn typing_profile(samples: &[(f64, usize)]) -> TypingProfile {
    let mut jumps = 0usize;
    let mut first_text = None;
    let mut empty_before = false;
    if samples.len() < 3 {
        return TypingProfile { jumps, first_text_sec: None, empty_before };
    }
    let base = samples.iter().map(|s| s.1).min().unwrap_or(0);
    let peak = samples.iter().map(|s| s.1).max().unwrap_or(0);
    let span = peak.saturating_sub(base);
    if span < 200 {
        return TypingProfile { jumps, first_text_sec: None, empty_before };
    }
    let step_min = (span / 12).max(60);
    let text_level = base + span / 5;
    let mut seen_empty = false;
    for i in 0..samples.len() {
        if samples[i].1 <= base + span / 10 {
            seen_empty = true;
        }
        if first_text.is_none() && samples[i].1 >= text_level {
            first_text = Some(samples[i].0);
            empty_before = seen_empty;
        }
    }
    // Count increasing steps until the peak is reached (ignore decreases, e.g. send/clear).
    let mut level = samples[0].1;
    for w in samples.windows(2) {
        let (_, a) = w[0];
        let (_, b) = w[1];
        if b > a + step_min && b > level {
            jumps += 1;
            level = b;
        }
        if b > level {
            level = b;
        }
    }
    TypingProfile { jumps, first_text_sec: first_text, empty_before }
}

/// Checks one typing segment range of an assembled video (output timeline seconds).
pub async fn typing_advisory_for_range(path: &Path, seg_name: &str, start: f64, dur: f64) -> Option<String> {
    let mut samples: Vec<(f64, usize)> = Vec::new();
    for_each_frame(path, 10.0, None, Some(start), Some(dur), |f| {
        samples.push((f.at_sec, lower_band_dark(&f)));
        true
    })
    .await
    .ok()?;
    let p = typing_profile(&samples);
    if p.first_text_sec.is_some() && p.jumps <= 1 {
        return Some(format!(
            "Instant-typing advisory: in segment '{seg_name}' ({start:.2}s..{:.2}s) the typed prompt appears all at once around {:.2}s instead of progressing character by character. Record with the empty input box visible BEFORE typing starts, type with browser `keyboard` (real keystrokes), and start Part A ~0.2s before the keyboard action begins; verify consecutive Part A frames show growing text.",
            start + dur,
            p.first_text_sec.unwrap_or(start)
        ));
    }
    None
}

/// Checks a source recording around its typing action: was the input visible while typing?
pub async fn recording_typing_advisory(path: &Path, display: &str, type_start: f64, type_end: f64) -> Option<String> {
    let s = (type_start - 1.0).max(0.0);
    let d = (type_end - s) + 0.6;
    let mut samples: Vec<(f64, usize)> = Vec::new();
    for_each_frame(path, 5.0, None, Some(s), Some(d), |f| {
        samples.push((f.at_sec, lower_band_dark(&f)));
        true
    })
    .await
    .ok()?;
    let p = typing_profile(&samples);
    let first = p.first_text_sec?;
    if p.jumps <= 1 && first >= type_end - 0.3 {
        return Some(format!(
            "Recording typing advisory: in {display} the prompt text only becomes visible around {first:.2}s, at/after the keyboard action ended ({type_start:.2}s..{type_end:.2}s), so live typing is not on screen. Make sure the empty input box is visible before typing (click into it, scroll it into view), type with real keystrokes, and re-record."
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rss_kb() -> u64 {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        status
            .lines()
            .find_map(|l| l.strip_prefix("VmRSS:"))
            .and_then(|v| v.split_whitespace().next())
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    }

    fn start_rss_peak() -> (
        u64,
        std::sync::Arc<std::sync::atomic::AtomicU64>,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
        std::thread::JoinHandle<()>,
    ) {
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
        (before, peak, stop, sampler)
    }

    #[test]
    fn oversized_frames_are_scaled_under_the_byte_cap() {
        let (w, h, scaled) = fit_frame_size(1920, 1080);
        assert!(!scaled);
        assert_eq!((w, h), (1920, 1080));
        let (w, h, scaled) = fit_frame_size(7680, 4320);
        assert!(scaled);
        assert!(w * h * 3 <= MAX_FRAME_BYTES, "{w}x{h}");
        assert_eq!(w % 2, 0);
        assert_eq!(h % 2, 0);
    }

    #[tokio::test]
    async fn bottom_cut_on_1080p_video_keeps_memory_bounded() {
        if !crate::screen::on_path("ffmpeg") || !crate::screen::on_path("ffprobe") {
            return;
        }
        let dir = std::env::temp_dir().join(format!("zev-vmem-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let video = dir.join("sample1080.mp4");
        let st = std::process::Command::new("ffmpeg")
            .args([
                "-nostdin", "-v", "error", "-y",
                "-f", "lavfi", "-i", "testsrc2=size=1920x1080:rate=30:duration=12",
                "-c:v", "libx264", "-pix_fmt", "yuv420p", "-preset", "ultrafast",
            ])
            .arg(&video)
            .status()
            .unwrap();
        assert!(st.success());
        let unbounded = 12.0 * 4.0 * 1920.0 * 1080.0 * 3.0;
        assert!(
            unbounded > 200.0 * 1024.0 * 1024.0,
            "fixture must be large enough to show the old retain-all blowup"
        );

        let (before, peak, stop, sampler) = start_rss_peak();
        let _bottom = bottom_cut_advisories(&video).await;
        let _jumps = jump_back_advisories(&video).await;
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = sampler.join();
        let peak = peak.load(std::sync::atomic::Ordering::Relaxed);
        let delta_mb = (peak.saturating_sub(before) as f64) / 1024.0;
        eprintln!(
            "MEM visual_checks rss_before_kb={before} rss_peak_kb={peak} delta_peak_mb={delta_mb:.1} unbounded_retain_mb={:.1}",
            unbounded / 1024.0 / 1024.0
        );
        assert!(
            delta_mb < 80.0,
            "visual checks grew RSS by {delta_mb:.1} MiB; decoded 1080p frames must be streamed, not kept"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn typing_profile_distinguishes_progressive_from_instant() {
        let instant: Vec<(f64, usize)> = vec![(0.0, 1300), (0.1, 1310), (0.2, 1300), (0.3, 2050), (0.4, 2060), (0.5, 2055), (0.6, 2060)];
        let p = typing_profile(&instant);
        assert!(p.jumps <= 1, "instant {p:?}");
        let prog: Vec<(f64, usize)> = vec![(0.0, 1540), (0.5, 1540), (1.0, 2800), (1.5, 2900), (2.0, 2900), (2.5, 3119), (3.0, 3119), (3.5, 3354), (4.0, 3354)];
        let p2 = typing_profile(&prog);
        assert!(p2.jumps >= 3, "progressive {p2:?}");
    }
}
