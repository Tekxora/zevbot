//! Structured, VO-synced video assembly pipeline (video_assemble).
//!
//! Accepts a JSON storyboard manifest, validates every source clip (refusing recordings
//! flagged with 404/error pages and blocking accidental duplicate clip overlaps), normalizes
//! UI recordings with 1:1 non-stretching browser-chrome crop and focal-point zoom/pan at 60fps
//! (clean frame duplication, never optical-flow interpolation), mixes VO + per-track loudness-
//! normalized scene music with true sidechain voice ducking & smooth fades + library SFX
//! mastered to -14 LUFS (48kHz stereo), and automatically runs video_inspect on the master.

use crate::{AppState, db::Bot};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use tokio::process::Command;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SegmentSpec {
    pub name: Option<String>,
    pub source: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub src_start_sec: f64,
    pub duration_sec: f64,
    #[serde(default)]
    pub crop_mode: Option<String>,
    #[serde(default)]
    pub crop_top_px: Option<u32>,
    #[serde(default)]
    pub pad_color: Option<String>,
    #[serde(default)]
    pub motion: Option<String>,
    #[serde(default)]
    pub push_in_pct: Option<f64>,
    #[serde(default)]
    pub start_zoom: Option<f64>,
    #[serde(default)]
    pub focus: Option<String>,
    #[serde(default)]
    pub focus_x: Option<f64>,
    #[serde(default)]
    pub focus_y: Option<f64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardStop {
    pub start_sec: f64,
    pub end_sec: f64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicSpec {
    pub source: String,
    #[serde(default = "default_music_db")]
    pub volume_db: f64,
    #[serde(default)]
    pub start_sec: f64,
    #[serde(default)]
    pub end_sec: Option<f64>,
    #[serde(default)]
    pub fade_in_sec: Option<f64>,
    #[serde(default)]
    pub fade_out_sec: Option<f64>,
    #[serde(default)]
    pub hard_stops: Vec<HardStop>,
    #[serde(default = "default_true")]
    pub loop_track: bool,
}

fn default_true() -> bool {
    true
}

fn default_music_db() -> f64 {
    -26.0
}

fn default_sfx_db() -> f64 {
    -18.0
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SfxSpec {
    pub source: String,
    pub at_sec: f64,
    #[serde(default = "default_sfx_db")]
    pub volume_db: f64,
}

fn safe_hex_color(raw: Option<&str>) -> String {
    let s = raw
        .unwrap_or("0x0A0C0B")
        .trim()
        .trim_start_matches('#')
        .trim_start_matches("0x");
    if s.len() == 6 && s.chars().all(|c| c.is_ascii_hexdigit()) {
        format!("0x{}", s.to_ascii_uppercase())
    } else {
        "0x0A0C0B".into()
    }
}

/// Resolves a named focal preset and/or explicit normalized focusX/focusY (0.0..=1.0)
/// into clamped (fx, fy) coordinates used to anchor zoom/pan crops.
pub fn resolve_focus(focus: Option<&str>, focus_x: Option<f64>, focus_y: Option<f64>) -> (f64, f64) {
    // Anchor edge focus presets flush to the requested edge (0.0 / 1.0) so sidebars
    // (a chat on the right, a menu on the left) and bottom prompt inputs are
    // never clipped off-screen when zoomed. Explicit focusX/focusY still override.
    let (base_x, base_y) = match focus.unwrap_or("center").trim().to_ascii_lowercase().as_str() {
        "left" => (0.0, 0.5),
        "right" => (1.0, 0.5),
        "top" => (0.5, 0.0),
        "bottom" => (0.5, 1.0),
        "top_left" | "top-left" => (0.0, 0.0),
        "top_right" | "top-right" => (1.0, 0.0),
        "bottom_left" | "bottom-left" => (0.0, 1.0),
        "bottom_right" | "bottom-right" => (1.0, 1.0),
        _ => (0.5, 0.5),
    };
    let fx = focus_x.unwrap_or(base_x).clamp(0.0, 1.0);
    let fy = focus_y.unwrap_or(base_y).clamp(0.0, 1.0);
    (fx, fy)
}

/// Builds the ffmpeg video filter for one segment. UI recordings use 1:1 non-stretching
/// browser-chrome crop + obsidian pad, focal-point zoom/pan, and clean frame duplication.
pub fn segment_video_filter(seg: &SegmentSpec, width: u32, height: u32, fps: u32) -> String {
    let kind = seg.kind.as_deref().unwrap_or("full");
    let crop_mode = seg
        .crop_mode
        .as_deref()
        .unwrap_or(if kind == "ui" { "chrome_1to1" } else { "full" });
    let motion = seg.motion.as_deref().unwrap_or("none");
    let pct = seg.push_in_pct.unwrap_or(0.05).clamp(0.0, 0.60);
    let base_zoom = seg.start_zoom.unwrap_or(1.0).clamp(1.0, 2.5);
    let dur = seg.duration_sec.max(0.1);
    let (fx, mut fy) = resolve_focus(seg.focus.as_deref(), seg.focus_x, seg.focus_y);
    // chrome_1to1 keeps the recording's bottom rows and adds a thin ambient margin below them.
    // A centre-anchored push-in crops that bottom margin AND the bottom of the UI, which sliced
    // a chat input (sitting at the very bottom of the recording) through its text.
    // Default vertical anchor for chrome_1to1 is therefore the bottom edge, so zoom grows into
    // the top ambient margin instead. Explicit focusY or a top-anchored focus preset still wins.
    let ui_kind = seg.kind.as_deref() == Some("ui");
    let cm = seg
        .crop_mode
        .as_deref()
        .unwrap_or(if ui_kind { "chrome_1to1" } else { "full" });
    let top_anchored = matches!(
        seg.focus.as_deref().map(|f| f.trim().to_ascii_lowercase()).as_deref(),
        Some("top") | Some("top_left") | Some("top-left") | Some("top_right") | Some("top-right")
    );
    if matches!(cm, "chrome_1to1" | "chrome_ambient") && seg.focus_y.is_none() && !top_anchored {
        fy = 1.0;
    }

    let motion_chain = |w: u32, h: u32| -> String {
        if motion == "none" {
            if base_zoom <= 1.001 {
                return String::new();
            }
            let sw = ((w as f64 * base_zoom) / 2.0).round() as u32 * 2;
            let sh = ((h as f64 * base_zoom) / 2.0).round() as u32 * 2;
            let x_expr = format!("max(0,min((iw-{w})*{fx:.4},iw-{w}))");
            let y_expr = format!("max(0,min((ih-{h})*{fy:.4},ih-{h}))");
            return format!(",scale={sw}:{sh}:flags=lanczos,crop={w}:{h}:'{x_expr}':'{y_expr}'");
        }
        match motion {
            "pan_down" | "pan_up" | "pan_right" | "pan_left" => {
                let pan_scale = base_zoom + pct.max(0.06);
                let sw = ((w as f64 * pan_scale) / 2.0).round() as u32 * 2;
                let sh = ((h as f64 * pan_scale) / 2.0).round() as u32 * 2;
                let (x_expr, y_expr) = match motion {
                    "pan_down" => (
                        format!("max(0,min((iw-{w})*{fx:.4},iw-{w}))"),
                        format!("max(0,min((ih-{h})*min(t/{dur:.3},1),ih-{h}))"),
                    ),
                    "pan_up" => (
                        format!("max(0,min((iw-{w})*{fx:.4},iw-{w}))"),
                        format!("max(0,min((ih-{h})*(1-min(t/{dur:.3},1)),ih-{h}))"),
                    ),
                    "pan_right" => (
                        format!("max(0,min((iw-{w})*min(t/{dur:.3},1),iw-{w}))"),
                        format!("max(0,min((ih-{h})*{fy:.4},ih-{h}))"),
                    ),
                    _ => (
                        format!("max(0,min((iw-{w})*(1-min(t/{dur:.3},1)),iw-{w}))"),
                        format!("max(0,min((ih-{h})*{fy:.4},ih-{h}))"),
                    ),
                };
                format!(",scale={sw}:{sh}:flags=lanczos,crop={w}:{h}:'{x_expr}':'{y_expr}'")
            }
            _ => {
                if pct <= 0.001 && base_zoom <= 1.001 {
                    return String::new();
                }
                let z_expr = if motion == "push_out" {
                    format!("{base_zoom:.4}+{pct:.4}*(1-min(t/{dur:.3},1))")
                } else {
                    format!("{base_zoom:.4}+{pct:.4}*min(t/{dur:.3},1)")
                };
                // Reference t-driven scaled width/height directly inside crop x/y so FFmpeg 4.4
                // re-evaluates the anchor on every frame (otherwise crop stays frozen at t=0
                // and right/bottom-anchored panels drift off-screen as zoom grows!).
                let sw_expr = format!("trunc({w}*({z_expr})/2)*2");
                let sh_expr = format!("trunc({h}*({z_expr})/2)*2");
                let x_expr = format!("max(0,min(({sw_expr}-{w})*{fx:.4},{sw_expr}-{w}))");
                let y_expr = format!("max(0,min(({sh_expr}-{h})*{fy:.4},{sh_expr}-{h}))");
                format!(
                    ",scale=w='{sw_expr}':h='{sh_expr}':eval=frame:flags=lanczos,crop={w}:{h}:'{x_expr}':'{y_expr}'"
                )
            }
        }
    };

    match crop_mode {
        "chrome_1to1" | "chrome_ambient" => {
            // Crop browser chrome off the top while keeping 100% of the full 1920px width intact
            // (zero left/right UI edge clipping) and filling the top/bottom vertical margin with
            // a softly blurred, color-matched ambient continuation of the UI (zero black bars).
            let top = seg.crop_top_px.unwrap_or(87).min(height.saturating_sub(64));
            let cropped_h = height.saturating_sub(top);
            let pad_y = top / 2;
            let blur_r = (height / 60).clamp(4, 18);
            let m = motion_chain(width, height);
            format!(
                "crop={width}:{cropped_h}:0:{top},split[fg][bg];[bg]scale={width}:{height}:force_original_aspect_ratio=increase:flags=bilinear,crop={width}:{height},boxblur={blur_r}:2[bgb];[bgb][fg]overlay=0:{pad_y},fps={fps}{m},format=yuv420p"
            )
        }
        "chrome_fill" => {
            // Explicit opt-in: scale-to-cover full-bleed crop (trims ~84px off left/right at 1080p).
            let top = seg.crop_top_px.unwrap_or(87).min(height.saturating_sub(64));
            let cropped_h = height.saturating_sub(top);
            let (fx, _fy) = resolve_focus(seg.focus.as_deref(), seg.focus_x, seg.focus_y);
            let m = motion_chain(width, height);
            format!(
                "crop={width}:{cropped_h}:0:{top},scale={width}:{height}:force_original_aspect_ratio=increase:flags=lanczos,crop={width}:{height}:'trunc((iw-{width})*{fx:.4})':0,fps={fps}{m},format=yuv420p"
            )
        }
        "chrome_pad" => {
            let top = seg.crop_top_px.unwrap_or(87).min(height.saturating_sub(64));
            let cropped_h = height.saturating_sub(top);
            let pad_y = top / 2;
            let color = safe_hex_color(seg.pad_color.as_deref());
            let m = motion_chain(width, cropped_h);
            format!(
                "crop={width}:{cropped_h}:0:{top},fps={fps}{m},pad={width}:{height}:0:{pad_y}:color={color},format=yuv420p"
            )
        }
        "fit" => {
            let color = safe_hex_color(seg.pad_color.as_deref());
            let m = motion_chain(width, height);
            format!(
                "scale={width}:{height}:force_original_aspect_ratio=decrease:flags=lanczos,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2:color={color},fps={fps}{m},format=yuv420p"
            )
        }
        _ => {
            let m = motion_chain(width, height);
            format!("scale={width}:{height}:flags=lanczos,fps={fps}{m},format=yuv420p")
        }
    }
}

/// Checks whether two non-image segments reuse overlapping time ranges of the same source video.
pub fn check_duplicate_source_overlaps(segments: &[SegmentSpec]) -> Option<String> {
    let mut overlaps = Vec::new();
    for i in 0..segments.len() {
        let a = &segments[i];
        if a.kind.as_deref() == Some("image") {
            continue;
        }
        let a_src = strip_outputs_prefix(&a.source);
        let a_start = a.src_start_sec.max(0.0);
        let a_end = a_start + a.duration_sec;
        for j in (i + 1)..segments.len() {
            let b = &segments[j];
            if b.kind.as_deref() == Some("image") {
                continue;
            }
            let b_src = strip_outputs_prefix(&b.source);
            if a_src != b_src {
                continue;
            }
            let b_start = b.src_start_sec.max(0.0);
            let b_end = b_start + b.duration_sec;
            let ov = a_end.min(b_end) - a_start.max(b_start);
            let min_dur = a.duration_sec.min(b.duration_sec).max(0.01);
            if ov > 0.5 && (ov >= 1.5 || ov / min_dur > 0.35) {
                let a_name = a.name.as_deref().unwrap_or("seg");
                let b_name = b.name.as_deref().unwrap_or("seg");
                overlaps.push(format!(
                    "'{a_name}' ([{a_start:.2}s..{a_end:.2}s]) & '{b_name}' ([{b_start:.2}s..{b_end:.2}s]) overlap by {ov:.2}s on {a_src}"
                ));
            }
        }
    }
    if overlaps.is_empty() {
        None
    } else {
        Some(format!(
            "duplicate_source_overlap: repeated clip range(s) detected: {}. Adjust srcStartSec or use a different recording (or pass allowDuplicateClips: true only if intentional).",
            overlaps.join("; ")
        ))
    }
}

/// Builds the ffmpeg filter_complex audio graph with:
/// - VO normalization + sidechain trigger split
/// - Per-track loudness normalization (loudnorm + dynaudnorm) so quiet/loud music tracks and
///   internal chorus drops never cause sudden volume spikes
/// - Smooth fade-in/fade-out at track boundaries and smooth ramp on hardStops
/// - True automatic VO ducking via sidechaincompress keyed off the VO stem
/// - Safety limiter + final broadcast loudness mastering (-14 LUFS, -1.5 dBTP)
pub fn build_audio_filter_graph(
    vo_idx: Option<usize>,
    music_specs: &[(usize, &MusicSpec)],
    sfx_specs: &[(usize, &SfxSpec)],
    total_dur: f64,
    target_lufs: f64,
    ducking: bool,
) -> Option<String> {
    if vo_idx.is_none() && music_specs.is_empty() && sfx_specs.is_empty() {
        return None;
    }
    let mut filter_parts: Vec<String> = Vec::new();
    let mut final_mix_labels: Vec<String> = Vec::new();
    let has_vo_and_music = vo_idx.is_some() && !music_specs.is_empty() && ducking;

    if let Some(idx) = vo_idx {
        if has_vo_and_music {
            filter_parts.push(format!(
                "[{idx}:a]aresample=48000,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,highpass=f=70,acompressor=threshold=-18dB:ratio=2.5:attack=10:release=120:makeup=1,apad=whole_dur={total_dur:.3},aresample=48000,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,asplit=2[vo_mix][vo_sc]"
            ));
            final_mix_labels.push("[vo_mix]".into());
        } else {
            filter_parts.push(format!(
                "[{idx}:a]aresample=48000,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,highpass=f=70,apad=whole_dur={total_dur:.3}[vo]"
            ));
            final_mix_labels.push("[vo]".into());
        }
    }

    let mut music_labels: Vec<String> = Vec::new();
    for (mi, (idx, ms)) in music_specs.iter().enumerate() {
        let start = ms.start_sec.max(0.0);
        let delay_ms = (start * 1000.0).round() as u64;
        let seg_dur = ms
            .end_sec
            .map(|end| (end - start).max(0.2))
            .unwrap_or_else(|| (total_dur - start).max(0.2));
        // Honor explicit caller-requested volumeDb (-40..+6 dB); default when omitted is -26.0 dB.
        let vol_db = ms.volume_db.clamp(-40.0, 6.0);
        let fade_in = ms.fade_in_sec.unwrap_or(0.6).clamp(0.0, (seg_dur * 0.4).min(3.0));
        let fade_out = ms.fade_out_sec.unwrap_or(0.8).clamp(0.0, (seg_dur * 0.4).min(3.0));

        // Normalize every music track's integrated & dynamic loudness BEFORE applying target gain.
        // Crucially resample back to 48kHz fltp after loudnorm (FFmpeg 4.4 loudnorm outputs 192kHz,
        // which otherwise breaks sidechaincompress format negotiation against 48kHz VO!).
        let mut chain = format!(
            "[{idx}:a]aresample=48000,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,atrim=0:{seg_dur:.3},asetpts=PTS-STARTPTS,loudnorm=I=-18:TP=-2:LRA=6,dynaudnorm=f=250:g=31:p=0.7:m=6:s=12,aresample=48000,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,volume={vol_db:.1}dB"
        );
        if fade_in > 0.01 {
            chain.push_str(&format!(",afade=t=in:st=0:d={fade_in:.3}"));
        }
        if fade_out > 0.01 && seg_dur > fade_out + 0.05 {
            let out_st = (seg_dur - fade_out).max(0.0);
            chain.push_str(&format!(",afade=t=out:st={out_st:.3}:d={fade_out:.3}"));
        }
        for hs in &ms.hard_stops {
            let s = (hs.start_sec - start).max(0.0);
            let e = (hs.end_sec - start).max(s + 0.05);
            let pre = (s - 0.08).max(0.0);
            let post = e + 0.15;
            chain.push_str(&format!(
                ",volume='if(between(t,{s:.3},{e:.3}),0,if(between(t,{pre:.3},{s:.3}),({s:.3}-t)/0.08,if(between(t,{e:.3},{post:.3}),(t-{e:.3})/0.15,1)))':eval=frame"
            ));
        }
        if delay_ms > 0 {
            chain.push_str(&format!(",adelay={delay_ms}|{delay_ms}"));
        }
        let lbl = format!("[m{mi}]");
        chain.push_str(&lbl);
        filter_parts.push(chain);
        music_labels.push(lbl);
    }

    if !music_labels.is_empty() {
        let bus_lbl = if music_labels.len() == 1 {
            let single = music_labels.remove(0);
            filter_parts.push(format!(
                "{single}apad=whole_dur={total_dur:.3},aresample=48000,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo[music_bus]"
            ));
            "[music_bus]".to_string()
        } else {
            let n = music_labels.len();
            let joined = music_labels.join("");
            filter_parts.push(format!(
                "{joined}amix=inputs={n}:duration=longest:normalize=0,apad=whole_dur={total_dur:.3},aresample=48000,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo[music_bus]"
            ));
            "[music_bus]".to_string()
        };

        if has_vo_and_music {
            filter_parts.push(format!(
                "{bus_lbl}[vo_sc]sidechaincompress=threshold=0.02:ratio=6:attack=30:release=450:makeup=1:knee=4:detection=rms,aresample=48000,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo[music_ducked]"
            ));
            final_mix_labels.push("[music_ducked]".into());
        } else {
            final_mix_labels.push(bus_lbl);
        }
    }

    for (si, (idx, ss)) in sfx_specs.iter().enumerate() {
        let delay_ms = (ss.at_sec.max(0.0) * 1000.0).round() as u64;
        let lbl = format!("[sfx{si}]");
        filter_parts.push(format!(
            "[{idx}:a]aresample=48000,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,volume={:.1}dB,adelay={delay_ms}|{delay_ms}{lbl}",
            ss.volume_db.clamp(-40.0, 6.0)
        ));
        final_mix_labels.push(lbl);
    }

    let n = final_mix_labels.len();
    let joined = final_mix_labels.join("");
    if n == 1 {
        filter_parts.push(format!(
            "{joined}alimiter=limit=0.89:attack=5:release=50,loudnorm=I={target_lufs:.1}:TP=-1.5:LRA=9,aresample=48000,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,atrim=0:{total_dur:.3}[aout]"
        ));
    } else {
        filter_parts.push(format!(
            "{joined}amix=inputs={n}:duration=longest:normalize=0,alimiter=limit=0.89:attack=5:release=50,loudnorm=I={target_lufs:.1}:TP=-1.5:LRA=9,aresample=48000,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,atrim=0:{total_dur:.3}[aout]"
        ));
    }
    Some(filter_parts.join(";"))
}

/// Checks whether any recorded browser error overlaps [src_start, src_start + dur].
pub fn check_recording_errors(
    meta: &crate::video_qa::RecordingMetaRecord,
    src_start: f64,
    dur: f64,
) -> Option<String> {
    if !meta.has_errors || meta.errors.is_empty() {
        return None;
    }
    let end = src_start + dur;
    let mut hits = Vec::new();
    for e in &meta.errors {
        let at = e["atSec"].as_f64().unwrap_or(0.0);
        if at + 2.0 >= src_start && at <= end + 1.0 {
            let detail = e["detail"].as_str().unwrap_or("page error");
            hits.push(format!("{at:.1}s ({detail})"));
        }
    }
    if hits.is_empty() {
        return None;
    }
    Some(format!(
        "Clip {} has recorded browser/page error(s) overlapping [{:.1}s..{:.1}s]: {}. Re-record on the valid route or adjust srcStartSec.",
        meta.video_path, src_start, end, hits.join(", ")
    ))
}

fn strip_outputs_prefix(s: &str) -> &str {
    s.trim()
        .strip_prefix("/outputs/")
        .or_else(|| s.trim().strip_prefix("outputs/"))
        .unwrap_or(s.trim())
}

fn resolve_clip(app: &AppState, bot_id: &str, raw: &str) -> Result<(PathBuf, String), String> {
    let rel = strip_outputs_prefix(raw);
    if let Ok(p) = crate::broker_files::resolve_named(app, bot_id, rel, true) {
        if p.is_file() {
            return Ok((p, format!("/outputs/{rel}")));
        }
    }
    if let Ok(p) = crate::broker_files::resolve_named(app, bot_id, raw.trim(), false) {
        if p.is_file() {
            return Ok((p, raw.trim().to_string()));
        }
    }
    Err(format!("Source file not found in /outputs or workspace: {raw}"))
}

pub fn tools() -> Vec<Value> {
    vec![json!({
        "type": "function",
        "function": {
            "name": "video_assemble",
            "description": "Assemble a broadcast-grade video from a structured JSON storyboard manifest in one call. Validates all clips (refusing recordings with 404/page errors and blocking accidental duplicate clip overlaps), crops 1920x1080 UI recordings 1:1 without vertical stretch (chrome_1to1), supports focal-point zoom/pan (set focus: 'right' or focusX/focusY for a panel at the right side, so it never get clipped off-screen), mixes VO + per-track loudness-normalized music with automatic sidechain VO ducking & smooth crossfades + library SFX mastered to -14 LUFS, and automatically runs video_inspect on the finished master.",
            "parameters": {
                "type": "object",
                "properties": {
                    "output": { "type": "string", "description": "Relative /outputs path for the finished MP4 (e.g. work/final-v1.mp4)." },
                    "segments": {
                        "type": "array",
                        "minItems": 1,
                        "description": "Ordered visual segments aligned to VO cues from voice_timings.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string" },
                                "source": { "type": "string", "description": "Relative /outputs path (e.g. recordings/pricing-xxx.mp4 or work/scene1.mp4)." },
                                "kind": { "type": "string", "enum": ["ui", "full", "image"], "description": "ui = 1:1 browser-chrome crop; full = full-frame render; image = still image." },
                                "srcStartSec": { "type": "number", "description": "Start offset in source clip (seconds, default 0)." },
                                "durationSec": { "type": "number", "description": "Duration of this segment in final video (seconds)." },
                                "cropMode": { "type": "string", "enum": ["chrome_1to1", "full", "fit"] },
                                "cropTopPx": { "type": "integer", "description": "Browser chrome pixels to crop from top in chrome_1to1 mode (default 87)." },
                                "padColor": { "type": "string", "description": "Hex pad color (default 0x0A0C0B)." },
                                "motion": { "type": "string", "enum": ["none", "push_in", "push_out", "pan_down", "pan_up", "pan_right", "pan_left"], "description": "Native smooth ffmpeg focal zoom/pan motion (default none). Use this instead of custom Python ffmpeg pipe scripts." },
                                "pushInPct": { "type": "number", "description": "Zoom/pan delta amount over the segment (0.0..0.60, default 0.05). Combine with startZoom for punch-in framing." },
                                "startZoom": { "type": "number", "description": "Optional initial zoom level (1.0..2.5, default 1.0). Use e.g. startZoom: 1.45, pushInPct: 0.15, focus: 'right' for readable close-ups of a panel at the right side." },
                                "focus": { "type": "string", "enum": ["center", "left", "right", "top", "bottom", "top_left", "top_right", "bottom_left", "bottom_right"], "description": "Focal anchor for zoom/pan (default 'center'). MUST set 'right' (or focusX: 0.85..1.0) for a panel at the right side." },
                                "focusX": { "type": "number", "description": "Explicit horizontal focal anchor 0.0 (left edge) .. 1.0 (right edge). Overrides focus preset X." },
                                "focusY": { "type": "number", "description": "Explicit vertical focal anchor 0.0 (top edge) .. 1.0 (bottom edge). Overrides focus preset Y." }
                            },
                            "required": ["source", "durationSec"],
                            "additionalProperties": false
                        }
                    },
                    "voAudio": { "type": "string", "description": "Optional relative /outputs path to voiceover audio WAV/MP3." },
                    "timingId": { "type": "string", "description": "Optional voice_timings id (passed to auto video_inspect for VO-subtitled beat contact sheet & sync verification)." },
                    "music": {
                        "type": "array",
                        "description": "Optional scene-based background music tracks (existing library only). Each track is automatically loudness-normalized, smoothly faded, and sidechain-ducked under VO.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "source": { "type": "string" },
                                "volumeDb": { "type": "number", "description": "Music bed level in dB (default -26.0 under VO so speech stays front-and-center; explicit values are honored if the user wants louder/quieter music)." },
                                "startSec": { "type": "number" },
                                "endSec": { "type": "number" },
                                "fadeInSec": { "type": "number", "description": "Smooth fade-in duration in seconds (default 0.6)." },
                                "fadeOutSec": { "type": "number", "description": "Smooth fade-out duration in seconds (default 0.8)." },
                                "hardStops": {
                                    "type": "array",
                                    "items": {
                                        "type": "object",
                                        "properties": { "startSec": { "type": "number" }, "endSec": { "type": "number" } },
                                        "required": ["startSec", "endSec"],
                                        "additionalProperties": false
                                    }
                                }
                            },
                            "required": ["source"],
                            "additionalProperties": false
                        }
                    },
                    "sfx": {
                        "type": "array",
                        "description": "Optional timestamped sound effects from local audio-library/ or ElevenLabs library.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "source": { "type": "string" },
                                "atSec": { "type": "number" },
                                "volumeDb": { "type": "number", "description": "SFX level in dB (default -18.0 so SFX never overpower VO; explicit values honored in -40..+6 dB)." }
                            },
                            "required": ["source", "atSec"],
                            "additionalProperties": false
                        }
                    },
                    "fps": { "type": "integer", "description": "Output frame rate (default 60)." },
                    "width": { "type": "integer", "description": "Output width (default 1920)." },
                    "height": { "type": "integer", "description": "Output height (default 1080)." },
                    "targetLufs": { "type": "number", "description": "Target loudness in LUFS (default -14.0)." },
                    "allowSilent": { "type": "boolean", "description": "Allow silent output without VO/music." },
                    "allowErrorClips": { "type": "boolean", "description": "Override recorded-error refusal (default false)." },
                    "ducking": { "type": "boolean", "description": "Automatically sidechain-duck music under VO (default true). Set false if the user's brief wants un-ducked music." },
                    "allowDuplicateClips": { "type": "boolean", "description": "Override duplicate_source_overlap guard (default false). Set true if the user's brief intentionally repeats a clip." },
                    "maxRecordingAgeHours": { "type": "number", "description": "Optional freshness guard: refuse recordings in /outputs/recordings/ older than this many hours." }
                },
                "required": ["output", "segments"],
                "additionalProperties": false
            }
        }
    })]
}

pub fn handles(name: &str) -> bool {
    name == "video_assemble"
}

pub async fn run(
    app: &AppState,
    bot: &Bot,
    _name: &str,
    v: &Value,
    images: &mut Vec<Value>,
) -> Result<Value, String> {
    let output_rel = strip_outputs_prefix(v["output"].as_str().ok_or("Missing output path")?);
    let output_host = crate::broker_files::resolve_named(app, &bot.id, output_rel, true)?;
    if let Some(parent) = output_host.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("Cannot create output folder: {e}"))?;
    }

    let segments: Vec<SegmentSpec> = serde_json::from_value(v["segments"].clone())
        .map_err(|e| format!("Invalid segments manifest: {e}"))?;
    if segments.is_empty() {
        return Err("At least one segment is required".into());
    }
    let fps = v["fps"].as_u64().unwrap_or(60).clamp(15, 60) as u32;
    let width = v["width"].as_u64().unwrap_or(1920).clamp(320, 3840) as u32;
    let height = v["height"].as_u64().unwrap_or(1080).clamp(240, 2160) as u32;
    let target_lufs = v["targetLufs"]
        .as_f64()
        .unwrap_or(crate::video_qa::DEFAULT_TARGET_LUFS);
    let allow_silent = v["allowSilent"].as_bool().unwrap_or(false);
    let allow_error_clips = v["allowErrorClips"].as_bool().unwrap_or(false);
    let allow_duplicate_clips = v["allowDuplicateClips"].as_bool().unwrap_or(false);
    let ducking = v["ducking"].as_bool().unwrap_or(true);
    let timing_id = v["timingId"].as_str();

    if !allow_duplicate_clips {
        if let Some(dup_err) = check_duplicate_source_overlaps(&segments) {
            return Err(dup_err);
        }
    }

    // Pre-flight validate all segments and check recording_meta for recorded 404/page errors,
    // idle pre-action sync advisories, and UI edge-crop / over-zoom framing advisories.
    let mut resolved_segs: Vec<(SegmentSpec, PathBuf, String)> = Vec::with_capacity(segments.len());
    let mut sync_advisories: Vec<String> = Vec::new();
    let mut framing_advisories: Vec<String> = Vec::new();
    let mut total_dur = 0.0f64;
    for seg in segments {
        if seg.duration_sec <= 0.05 || seg.duration_sec > 600.0 {
            return Err(format!("Invalid segment durationSec: {}", seg.duration_sec));
        }
        let (host, display) = resolve_clip(app, &bot.id, &seg.source)?;
        if let Some(max_h) = v["maxRecordingAgeHours"].as_f64().filter(|h| *h > 0.0) {
            if display.contains("/recordings/") {
                if let Ok(age) = std::fs::metadata(&host)
                    .and_then(|m| m.modified())
                    .and_then(|mt| {
                        mt.elapsed()
                            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))
                    })
                {
                    if age.as_secs_f64() > max_h * 3600.0 {
                        return Err(format!(
                            "Stale recording blocked: {} is {:.1}h old (limit {:.1}h). Capture a fresh interactive recording with record_screen.",
                            display,
                            age.as_secs_f64() / 3600.0,
                            max_h
                        ));
                    }
                }
            }
        }
        if let Some(meta) = crate::video_qa::load_recording_meta(&app.db.conn(), &display) {
            if !allow_error_clips {
                if let Some(err) = check_recording_errors(&meta, seg.src_start_sec, seg.duration_sec) {
                    return Err(err);
                }
            }
            if let Some(first_act) = meta.first_action_sec() {
                if first_act > 3.0 && seg.src_start_sec + 2.5 < first_act {
                    sync_advisories.push(format!(
                        "Sync advisory: segment '{}' uses srcStartSec={:.1}s on {}, but the first live browser action happened at {:.1}s — verify this range shows the spoken beat and not idle pre-action UI.",
                        seg.name.as_deref().unwrap_or("-"),
                        seg.src_start_sec,
                        display,
                        first_act
                    ));
                }
            }
            // Catch segments that start right AFTER a recorded keyboard/type action already finished
            // (so the viewer only sees static pre-typed text instead of live typing progression).
            if let Some((type_start, type_end)) = meta.first_typing_span() {
                let seg_name = seg.name.as_deref().unwrap_or("-");
                let seg_end = seg.src_start_sec + seg.duration_sec;
                let looks_like_typing = seg_name.to_ascii_lowercase().contains("typ")
                    || seg_name.to_ascii_lowercase().contains("ask")
                    || (seg.src_start_sec >= type_end - 0.15 && seg.src_start_sec <= type_end + 1.5);
                if looks_like_typing && seg.src_start_sec >= type_end - 0.15 {
                    sync_advisories.push(format!(
                        "Sync advisory (typing missed): segment '{seg_name}' starts at srcStartSec={:.2}s on {display}, which is at/after the recorded typing action finished ({type_start:.2}s..{type_end:.2}s). Start srcStartSec near {:.2}s so live typing progression is visible.",
                        seg.src_start_sec,
                        (type_start - 0.3).max(0.0)
                    ));
                }
                if looks_like_typing {
                    if let Some(enter_at) = meta.first_submit_after(type_start) {
                        if seg_end < enter_at + 0.95 && enter_at - type_start <= 8.0 {
                            sync_advisories.push(format!(
                                "Sync advisory (send/Enter cut off): segment '{seg_name}' ends at {:.2}s — only {:.2}s after Enter/send at {enter_at:.2}s on {display} (UI needs ~0.95s after Enter for the input to clear and the sent bubble to render). Extend duration or shift srcStartSec so the sent bubble is visible.",
                                seg_end,
                                seg_end - enter_at
                            ));
                        }
                    }
                }
            }
        }
        if seg.kind.as_deref() == Some("ui") {
            let seg_name = seg.name.as_deref().unwrap_or("-");
            if seg.crop_mode.as_deref() == Some("chrome_fill") {
                framing_advisories.push(format!(
                    "Framing advisory: segment '{seg_name}' uses cropMode='chrome_fill', which scales ~8.7% and trims ~84px from left/right edges (risking cut-off sidebar labels or right-aligned invoice/table columns). Prefer default cropMode='chrome_1to1' unless edge-cropping is intentional."
                ));
            }
            let base_z = seg.start_zoom.unwrap_or(1.0).clamp(1.0, 2.5);
            let push_pct = if seg.motion.as_deref().unwrap_or("none") == "none" {
                0.0
            } else {
                seg.push_in_pct.unwrap_or(0.05).clamp(0.0, 0.60)
            };
            let max_z = base_z + push_pct;
            let (fx, _fy) = resolve_focus(seg.focus.as_deref(), seg.focus_x, seg.focus_y);
            if fx >= 0.8 && base_z > 1.02 && base_z < 1.15 {
                let focus_lbl = seg.focus.as_deref().unwrap_or("right");
                framing_advisories.push(format!(
                    "Framing advisory (left-sidebar sliver): segment '{seg_name}' uses startZoom={base_z:.2} with focus='{focus_lbl}', which crops the left navigation sidebar down to an awkward sliver. Prefer full-width startZoom=1.0 (pushInPct 0.0-0.03) so both the left sidebar and right panel stay cleanly framed, or zoom >=1.18 if a close-up is intentional."
                ));
            }
            if max_z > 1.35 {
                let cropped_pct = (1.0 - 1.0 / max_z) * 100.0;
                let focus_lbl = seg.focus.as_deref().unwrap_or("center");
                framing_advisories.push(format!(
                    "Framing advisory: segment '{seg_name}' reaches {max_z:.2}x zoom (focus='{focus_lbl}'), cropping ~{cropped_pct:.0}% of frame height/width — inspect high-res start/mid/end frames in video_inspect to verify bottom prompt inputs, headers, or right-edge UI text are not clipped. For full-height sidebars like ZevBot AI, prefer full-width startZoom=1.0 (pushInPct 0.0-0.03) so the entire panel and sidebar stay intact."
                ));
            }
        }
        total_dur += seg.duration_sec;
        resolved_segs.push((seg, host, display));
    }

    let vo_path = match v["voAudio"].as_str() {
        Some(s) if !s.trim().is_empty() => Some(resolve_clip(app, &bot.id, s)?.0),
        _ => None,
    };
    let music_specs: Vec<MusicSpec> = if v["music"].is_array() {
        serde_json::from_value(v["music"].clone()).map_err(|e| format!("Invalid music spec: {e}"))?
    } else {
        Vec::new()
    };
    let mut resolved_music: Vec<(MusicSpec, PathBuf)> = Vec::new();
    for m in music_specs {
        let (p, _) = resolve_clip(app, &bot.id, &m.source)?;
        resolved_music.push((m, p));
    }
    let sfx_specs: Vec<SfxSpec> = if v["sfx"].is_array() {
        serde_json::from_value(v["sfx"].clone()).map_err(|e| format!("Invalid sfx spec: {e}"))?
    } else {
        Vec::new()
    };
    let mut resolved_sfx: Vec<(SfxSpec, PathBuf)> = Vec::new();
    for s in sfx_specs {
        let (p, _) = resolve_clip(app, &bot.id, &s.source)?;
        resolved_sfx.push((s, p));
    }

    // Temporary working dir inside bot scratch space for normalized segments.
    let tmp_dir = crate::broker_files::scratch_root(app, &bot.id)
        .join("work")
        .join(format!(".assemble-{}", crate::short_id()));
    tokio::fs::create_dir_all(&tmp_dir)
        .await
        .map_err(|e| format!("Cannot create assembly temp dir: {e}"))?;

    // The owner sees this render in the sub-agents list: segment, frames and time left.
    let track = crate::agents::Tracked::new(app, &bot.id, "render", "Video render");
    let total_frames = ((total_dur * fps as f64).round() as u64).max(1);
    let segments = resolved_segs.len();
    let mut frames_before = 0u64;
    let mut concat_lines = Vec::with_capacity(resolved_segs.len());
    for (idx, (seg, host, _)) in resolved_segs.iter().enumerate() {
        track.step(&format!("Segment {} of {segments}", idx + 1));
        let seg_out = tmp_dir.join(format!("seg_{idx:03}.mp4"));
        let vf = segment_video_filter(seg, width, height, fps);
        let mut cmd = Command::new("ffmpeg");
        cmd.args(crate::agents::FFMPEG_PROGRESS);
        cmd.args(["-nostdin", "-v", "error", "-y"]);
        if seg.kind.as_deref() == Some("image") {
            cmd.args(["-loop", "1", "-i"]).arg(host);
        } else {
            cmd.args(["-ss", &format!("{:.3}", seg.src_start_sec.max(0.0)), "-i"])
                .arg(host);
        }
        cmd.args([
            "-vf",
            &vf,
            "-t",
            &format!("{:.3}", seg.duration_sec),
            "-an",
            "-c:v",
            "libx264",
            "-preset",
            "fast",
            "-crf",
            "15",
            "-g",
            &fps.to_string(),
            "-bf",
            "0",
            "-video_track_timescale",
            "60000",
        ])
        .arg(&seg_out);
        let seg_frames = ((seg.duration_sec * fps as f64).round() as u64).max(1);
        let out = crate::agents::ffmpeg_tracked(&mut cmd, |p| {
            let done = (frames_before + p.frame.min(seg_frames)).min(total_frames);
            track.progress(done, total_frames, "frames", done as f64 / total_frames as f64 * 0.5);
        })
        .await
        .map_err(|e| format!("ffmpeg segment {idx} failed to start: {e}"))?;
        frames_before += seg_frames;
        if !out.status.success() {
            let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
            return Err(format!(
                "ffmpeg failed on segment {idx} ({} / {}): {}",
                seg.name.as_deref().unwrap_or("-"),
                seg.source,
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        let escaped = seg_out.display().to_string().replace('\'', "'\\''");
        concat_lines.push(format!("file '{escaped}'"));
    }

    let concat_txt = tmp_dir.join("concat.txt");
    tokio::fs::write(&concat_txt, concat_lines.join("\n") + "\n")
        .await
        .map_err(|e| format!("Cannot write concat list: {e}"))?;

    // Build final mux + audio mix command.
    let mut mux = Command::new("ffmpeg");
    mux.args(crate::agents::FFMPEG_PROGRESS);
    mux.args(["-nostdin", "-v", "error", "-y", "-f", "concat", "-safe", "0", "-i"])
        .arg(&concat_txt);

    let mut audio_inputs = 0usize;
    let mut vo_idx: Option<usize> = None;
    if let Some(ref vo) = vo_path {
        audio_inputs += 1;
        vo_idx = Some(audio_inputs);
        mux.arg("-i").arg(vo);
    }
    let mut music_indexed: Vec<(usize, &MusicSpec)> = Vec::with_capacity(resolved_music.len());
    for (ms, mp) in &resolved_music {
        audio_inputs += 1;
        if ms.loop_track {
            mux.args(["-stream_loop", "-1"]);
        }
        mux.arg("-i").arg(mp);
        music_indexed.push((audio_inputs, ms));
    }
    let mut sfx_indexed: Vec<(usize, &SfxSpec)> = Vec::with_capacity(resolved_sfx.len());
    for (ss, sp) in &resolved_sfx {
        audio_inputs += 1;
        mux.arg("-i").arg(sp);
        sfx_indexed.push((audio_inputs, ss));
    }

    if let Some(filter_graph) = build_audio_filter_graph(
        vo_idx,
        &music_indexed,
        &sfx_indexed,
        total_dur,
        target_lufs,
        ducking,
    ) {
        mux.args([
            "-filter_complex",
            &filter_graph,
            "-map",
            "0:v",
            "-map",
            "[aout]",
            "-c:v",
            "libx264",
            "-preset",
            "medium",
            "-crf",
            "17",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-ar",
            "48000",
            "-ac",
            "2",
            "-movflags",
            "+faststart",
            "-shortest",
        ]);
    } else {
        mux.args([
            "-map",
            "0:v",
            "-c:v",
            "libx264",
            "-preset",
            "medium",
            "-crf",
            "17",
            "-pix_fmt",
            "yuv420p",
            "-an",
            "-movflags",
            "+faststart",
        ]);
    }
    mux.arg(&output_host);

    track.step("Final mix and encode");
    let mux_out = crate::agents::ffmpeg_tracked(&mut mux, |p| {
        let done = ((p.seconds * fps as f64).round() as u64).min(total_frames);
        track.progress(done, total_frames, "frames", 0.5 + done as f64 / total_frames as f64 * 0.5);
    })
    .await
    .map_err(|e| format!("ffmpeg final mux failed to start: {e}"))?;
    track.step("Checking the finished video");
    let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
    if !mux_out.status.success() {
        return Err(format!(
            "ffmpeg final mux failed: {}",
            String::from_utf8_lossy(&mux_out.stderr).trim()
        ));
    }

    let display_out = format!("/outputs/{output_rel}");
    let mut qa = crate::video_qa::inspect_video_file(
        app,
        &bot.id,
        &output_host,
        &display_out,
        timing_id,
        target_lufs,
        crate::video_qa::DEFAULT_STATIC_THRESHOLD_SEC,
        allow_silent,
        true,
        None,
        images,
    )
    .await?;

    let max_music_db = resolved_music
        .iter()
        .map(|(m, _)| m.volume_db)
        .fold(f64::NEG_INFINITY, f64::max);
    let max_sfx_db = resolved_sfx
        .iter()
        .map(|(s, _)| s.volume_db)
        .fold(f64::NEG_INFINITY, f64::max);
    let mut balance_advisories: Vec<String> = Vec::new();
    if vo_path.is_some() && !resolved_music.is_empty() && max_music_db > -18.0 {
        balance_advisories.push(format!(
            "Advisory: music volumeDb ({max_music_db:.1} dB) is louder than typical commercial bed under VO (-26 dB default). Keep only if the user's brief requested louder music."
        ));
    }
    if vo_path.is_some() {
        for (ss, _) in &resolved_sfx {
            if ss.volume_db > -12.0 {
                balance_advisories.push(format!(
                    "Loud SFX advisory: '{}' at {:.2}s has volumeDb {:.1} dB (typical SFX under VO is -18 to -22 dB; comedic hard-stops -14 to -16 dB). Lower volumeDb unless the user's brief requested loud SFX.",
                    ss.source, ss.at_sec, ss.volume_db
                ));
            }
        }
    }
    // Pixel-level checks on the finished master and on the UI recordings it uses.
    let mut visual_advisories: Vec<String> = Vec::new();
    visual_advisories.extend(crate::video_visual_checks::bottom_cut_advisories(&output_host).await);
    visual_advisories.extend(crate::video_visual_checks::jump_back_advisories(&output_host).await);
    {
        let mut out_t = 0.0f64;
        let mut checked_sources: Vec<String> = Vec::new();
        for (seg, host, display) in &resolved_segs {
            let seg_start = out_t;
            out_t += seg.duration_sec;
            if seg.kind.as_deref() != Some("ui") {
                continue;
            }
            let seg_name = seg.name.as_deref().unwrap_or("-");
            let meta = crate::video_qa::load_recording_meta(&app.db.conn(), display);
            let typing = meta.as_ref().and_then(|m| m.first_typing_span());
            let name_typing = seg_name.to_ascii_lowercase().contains("typ");
            if let Some((ts, te)) = typing {
                let overlaps = seg.src_start_sec < te + 0.5 && seg.src_start_sec + seg.duration_sec > ts - 0.5;
                if overlaps || name_typing {
                    if let Some(a) = crate::video_visual_checks::typing_advisory_for_range(
                        &output_host, seg_name, seg_start, seg.duration_sec,
                    )
                    .await
                    {
                        visual_advisories.push(a);
                    }
                    if !checked_sources.contains(display) {
                        checked_sources.push(display.clone());
                        if let Some(a) =
                            crate::video_visual_checks::recording_typing_advisory(host, display, ts, te).await
                        {
                            visual_advisories.push(a);
                        }
                    }
                }
            }
            if (typing.is_some() || name_typing || seg_name.to_ascii_lowercase().contains("chat"))
                && !checked_sources.contains(&format!("bottom:{display}"))
            {
                checked_sources.push(format!("bottom:{display}"));
                if let Some(a) = crate::video_visual_checks::recording_bottom_cut_advisory(
                    host,
                    display,
                    seg.src_start_sec,
                    seg.duration_sec,
                )
                .await
                {
                    visual_advisories.push(a);
                }
            }
        }
    }
    let mut all_advisories = balance_advisories.clone();
    all_advisories.extend(sync_advisories.clone());
    all_advisories.extend(framing_advisories.clone());
    all_advisories.extend(visual_advisories.clone());
    if !all_advisories.is_empty() {
        if let Some(arr) = qa.get_mut("warnings").and_then(|w| w.as_array_mut()) {
            for adv in &all_advisories {
                arr.push(json!(adv));
            }
        }
    }
    if let Ok(sha) = crate::video_qa::sha256_file(&output_host) {
        crate::video_qa::save_assembly_advisories(&app.db.conn(), &sha, &bot.id, &all_advisories);
        // Keep the saved QA record in sync so the share gate / later reads see the advisories.
        // Bind first: a temporary MutexGuard inside the `if let` scrutinee lives until the end of
        // the block, and re-locking the DB mutex inside would deadlock.
        let saved_rec = crate::video_qa::load_qa(&app.db.conn(), &sha);
        if let Some(mut rec) = saved_rec {
            for adv in &all_advisories {
                if !rec.warnings.contains(adv) {
                    rec.warnings.push(adv.clone());
                }
            }
            let _ = crate::video_qa::save_qa(&app.db.conn(), &rec);
        }
    }
    {
        let unresolved: Vec<String> = qa
            .get("warnings")
            .and_then(|w| w.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str())
                    .filter(|w| w.contains("advisory") || w.contains("Advisory"))
                    .map(|w| w.to_string())
                    .collect()
            })
            .unwrap_or_default();
        if let Some(obj) = qa.as_object_mut() {
            obj.insert("unresolvedAdvisories".into(), json!(unresolved));
        }
    }
    let audio_balance = json!({
        "targetLufs": target_lufs,
        "hasVo": vo_path.is_some(),
        "duckingEnabled": ducking,
        "musicTrackCount": resolved_music.len(),
        "maxMusicVolumeDb": if resolved_music.is_empty() { Value::Null } else { json!((max_music_db * 10.0).round() / 10.0) },
        "sfxCount": resolved_sfx.len(),
        "maxSfxVolumeDb": if resolved_sfx.is_empty() { Value::Null } else { json!((max_sfx_db * 10.0).round() / 10.0) },
        "advisories": balance_advisories,
    });

    Ok(json!({
        "assembled": true,
        "output": display_out,
        "segments": resolved_segs.len(),
        "targetDurationSec": (total_dur * 1000.0).round() / 1000.0,
        "audioBalance": audio_balance,
        "syncAdvisories": sync_advisories,
        "framingAdvisories": framing_advisories,
        "visualAdvisories": visual_advisories,
        "advisories": all_advisories,
        "unresolvedAdvisoryCount": all_advisories.len(),
        "summaryRule": if all_advisories.is_empty() {
            "No unresolved advisories on this assembly.".to_string()
        } else {
            format!(
                "{} unresolved advisory(ies) on this assembly. Fix them or verify each one on full-res frames; the final summary to the owner must list any advisory that remains unresolved and must NOT claim 'no advisories' / 'koi advisory nahi'.",
                all_advisories.len()
            )
        },
        "qa": qa,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        db::Db,
        runner::{App, Config},
    };
    use std::path::Path;
    use std::time::Duration;

    fn sample_seg(name: &str, src: &str, start: f64, dur: f64) -> SegmentSpec {
        SegmentSpec {
            name: Some(name.into()),
            source: src.into(),
            kind: Some("ui".into()),
            src_start_sec: start,
            duration_sec: dur,
            crop_mode: None,
            crop_top_px: None,
            pad_color: None,
            motion: None,
            push_in_pct: None,
            start_zoom: None,
            focus: None,
            focus_x: None,
            focus_y: None,
        }
    }

    #[test]
    fn builds_non_stretching_chrome_crop_filter_for_ui_segments() {
        let seg = sample_seg("pricing", "recordings/v4_pricing.mp4", 1.0, 4.5);
        let f = segment_video_filter(&seg, 1920, 1080, 60);
        assert!(f.starts_with("crop=1920:993:0:87,split[fg][bg];"), "full-width ambient fill missing: {f}");
        assert!(f.contains("boxblur=18:2[bgb];[bgb][fg]overlay=0:43"), "ambient overlay missing: {f}");
        assert!(!f.contains("pad="), "default chrome_1to1 must have zero black letterbox bars");

        let mut fill = sample_seg("pricing_fill", "recordings/v4_pricing.mp4", 1.0, 4.5);
        fill.crop_mode = Some("chrome_fill".into());
        let ff = segment_video_filter(&fill, 1920, 1080, 60);
        assert!(ff.contains("force_original_aspect_ratio=increase"), "explicit chrome_fill still supported: {ff}");

        let mut padded = sample_seg("pricing_pad", "recordings/v4_pricing.mp4", 1.0, 4.5);
        padded.crop_mode = Some("chrome_pad".into());
        let fp = segment_video_filter(&padded, 1920, 1080, 60);
        assert!(fp.contains("pad=1920:1080:0:43"), "explicit chrome_pad still supported: {fp}");
    }

    #[test]
    fn resolves_focal_presets_and_builds_anchored_zoom_and_pan_filters() {
        assert_eq!(resolve_focus(None, None, None), (0.5, 0.5));
        assert_eq!(resolve_focus(Some("right"), None, None), (1.0, 0.5));
        assert_eq!(resolve_focus(Some("bottom_right"), None, None), (1.0, 1.0));
        assert_eq!(resolve_focus(Some("top_right"), None, None), (1.0, 0.0));
        assert_eq!(resolve_focus(Some("top_left"), None, None), (0.0, 0.0));
        assert_eq!(resolve_focus(Some("right"), Some(0.95), Some(0.35)), (0.95, 0.35));
        assert_eq!(resolve_focus(None, Some(1.5), Some(-0.2)), (1.0, 0.0));

        let mut seg = sample_seg("chat_panel", "recordings/chat.mp4", 0.5, 8.0);
        seg.motion = Some("push_in".into());
        seg.push_in_pct = Some(0.12);
        seg.focus = Some("right".into());
        let f = segment_video_filter(&seg, 1920, 1080, 60);
        assert!(f.contains("-1920)*1.0000"), "dynamic flush-right focal anchor missing: {f}");
        assert!(f.contains("0.1200"), "12% zoom missing: {f}");

        let mut zev = sample_seg("zev_closeup", "recordings/v7_zev.mp4", 0.5, 8.0);
        zev.motion = Some("push_in".into());
        zev.start_zoom = Some(1.22);
        zev.push_in_pct = Some(0.06);
        zev.focus = Some("bottom_right".into());
        let fz = segment_video_filter(&zev, 1920, 1080, 60);
        assert!(fz.contains("1.2200+0.0600*min"), "startZoom + pushInPct missing: {fz}");
        assert!(fz.contains("-1920)*1.0000"), "dynamic right focus missing: {fz}");
        assert!(fz.contains("-1080)*1.0000"), "dynamic bottom focus missing: {fz}");
        assert!(!fz.contains("(iw-1920)"), "crop must use t-driven width expression, not static iw: {fz}");

        let mut pan = sample_seg("builder", "recordings/builder.mp4", 0.0, 6.0);
        pan.motion = Some("pan_down".into());
        let fp = segment_video_filter(&pan, 1920, 1080, 60);
        assert!(fp.contains("min(t/6.000,1)"), "pan_down expression missing: {fp}");
    }

    #[test]
    fn blocks_overlapping_duplicate_source_clips() {
        let segs = vec![
            sample_seg("11_ui_onb1", "recordings/onboarding-a813ef14.mp4", 0.0, 4.94),
            sample_seg("12_ui_onb2", "recordings/onboarding-a813ef14.mp4", 0.2, 4.24),
        ];
        let err = check_duplicate_source_overlaps(&segs).unwrap();
        assert!(err.contains("duplicate_source_overlap"), "{err}");
        assert!(err.contains("11_ui_onb1") && err.contains("12_ui_onb2"), "{err}");

        let non_overlapping = vec![
            sample_seg("11_ui_onb1", "recordings/onboarding-a813ef14.mp4", 0.0, 4.5),
            sample_seg("13_ui_themes", "recordings/onboarding-a813ef14.mp4", 5.6, 3.16),
        ];
        assert!(check_duplicate_source_overlaps(&non_overlapping).is_none());
    }

    #[test]
    fn builds_audio_graph_with_normalization_fades_and_optional_sidechain_vo_ducking() {
        let m_default = MusicSpec {
            source: "music/track1.mp3".into(),
            volume_db: default_music_db(),
            start_sec: 2.0,
            end_sec: Some(30.0),
            fade_in_sec: Some(0.6),
            fade_out_sec: Some(0.8),
            hard_stops: vec![HardStop {
                start_sec: 12.0,
                end_sec: 13.0,
            }],
            loop_track: true,
        };
        let graph = build_audio_filter_graph(Some(1), &[(2, &m_default)], &[], 35.0, -14.0, true).unwrap();
        assert!(graph.contains("asplit=2[vo_mix][vo_sc]"), "{graph}");
        assert!(graph.contains("loudnorm=I=-18:TP=-2:LRA=6,dynaudnorm="), "{graph}");
        assert!(graph.contains("volume=-26.0dB"), "default -26 dB gain missing: {graph}");
        assert!(graph.contains("aresample=48000,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo"), "48kHz resample after loudnorm missing: {graph}");
        assert_eq!(default_sfx_db(), -18.0);
        assert!(graph.contains("afade=t=in:st=0:d=0.600"), "{graph}");
        assert!(graph.contains("afade=t=out:"), "{graph}");
        assert!(graph.contains("sidechaincompress="), "{graph}");
        assert!(graph.contains("alimiter=limit=0.89"), "{graph}");

        // Caller override: ducking = false + explicit louder volumeDb is honored.
        let m_loud = MusicSpec { volume_db: -8.0, ..m_default };
        let graph_noduck = build_audio_filter_graph(Some(1), &[(2, &m_loud)], &[], 35.0, -14.0, false).unwrap();
        assert!(!graph_noduck.contains("sidechaincompress="), "ducking override ignored: {graph_noduck}");
        assert!(graph_noduck.contains("volume=-8.0dB"), "explicit volumeDb override ignored: {graph_noduck}");
    }

    #[test]
    fn blocks_segment_overlapping_recorded_404_error() {
        let meta = crate::video_qa::RecordingMetaRecord {
            video_path: "/outputs/recordings/v3_pricing.mp4".into(),
            bot_id: "b1".into(),
            duration_sec: 32.0,
            has_errors: true,
            errors: vec![json!({"atSec": 3.2, "kind": "error_page", "detail": "This page does not exist"})],
            actions: vec![
                json!({"atSec": 1.0, "operation": "snapshot", "summary": ""}),
                json!({"atSec": 8.5, "operation": "click", "summary": "Next"}),
            ],
            static_segments: vec![],
            blank_frames: vec![],
            preview_sheet: None,
            created_at: 0,
        };
        assert!(check_recording_errors(&meta, 2.0, 4.5).is_some());
        assert!(check_recording_errors(&meta, 14.0, 4.0).is_none());
        assert_eq!(meta.first_action_sec(), Some(8.5));
        assert_eq!(
            crate::video_qa::parse_trailing_silence("[silencedetect @ 0x1] silence_start: 3.8
", 6.0),
            Some(2.2)
        );
        assert_eq!(
            crate::video_qa::parse_trailing_silence("[silencedetect @ 0x1] silence_start: 1.0
[silencedetect @ 0x1] silence_end: 2.5
", 6.0),
            None
        );
    }

    #[tokio::test]
    async fn video_assemble_builds_60fps_master_with_vo_ducking_and_passes_share_gate() {
        if !crate::screen::on_path("ffmpeg") || !crate::screen::on_path("ffprobe") {
            return;
        }
        let dir = std::env::temp_dir().join(format!("zev-assemble-{}", crate::short_id()));
        let db = Db::open(Path::new(":memory:")).unwrap();
        let bot = db.create_bot("Video Editor", "#abcdef", "orb", "pi", None, false);
        let cfg = Config {
            data_dir: dir.join("private"),
            workspace: dir.join("work"),
            user_name: "Owner".into(),
            bin_dir: dir.join("bin"),
            api_url: "http://localhost".into(),
            bot_token: "t".into(),
            run_timeout: Duration::from_secs(60),
            default_harness: "pi".into(),
        };
        let app = App::new(db, cfg, None);
        let out_dir = app.cfg.data_dir.join("outputs").join(&bot.id);
        std::fs::create_dir_all(out_dir.join("recordings")).unwrap();

        let clip = out_dir.join("recordings/c1.mp4");
        let vo = out_dir.join("vo.wav");
        let music = out_dir.join("music.wav");
        assert!(std::process::Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30:duration=4", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(&clip).status().unwrap().success());
        assert!(std::process::Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=3"])
            .arg(&vo).status().unwrap().success());
        assert!(std::process::Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=220:sample_rate=48000:duration=3"])
            .arg(&music).status().unwrap().success());

        let mut images = Vec::new();
        let manifest = json!({
            "output": "work/master.mp4",
            "width": 640,
            "height": 360,
            "fps": 60,
            "voAudio": "vo.wav",
            "music": [{
                "source": "music.wav",
                "startSec": 0.0,
                "endSec": 2.5,
                "volumeDb": -18.0
            }],
            "segments": [
                { "name": "s1", "source": "recordings/c1.mp4", "kind": "full", "srcStartSec": 0.0, "durationSec": 1.2 },
                { "name": "s2", "source": "recordings/c1.mp4", "kind": "full", "srcStartSec": 1.5, "durationSec": 1.3, "motion": "push_in", "pushInPct": 0.10, "focus": "right" }
            ]
        });
        let res = run(&app, &bot, "video_assemble", &manifest, &mut images).await.unwrap();
        assert_eq!(res["assembled"], true, "{res}");
        assert_eq!(res["qa"]["passed"], true, "{res}");
        assert_eq!(res["qa"]["metadata"]["fps"], 60.0);
        assert!(!images.is_empty());
        let master = out_dir.join("work/master.mp4");
        assert!(crate::video_qa::check_video_share_gate(&app, &bot.id, &master, false).unwrap().is_some());

        // Duplicate clip overlap must be rejected by default.
        let dup_manifest = json!({
            "output": "work/dup.mp4",
            "width": 640,
            "height": 360,
            "fps": 60,
            "allowSilent": true,
            "segments": [
                { "name": "a", "source": "recordings/c1.mp4", "kind": "full", "srcStartSec": 0.0, "durationSec": 2.0 },
                { "name": "b", "source": "recordings/c1.mp4", "kind": "full", "srcStartSec": 0.2, "durationSec": 1.8 }
            ]
        });
        let dup_err = run(&app, &bot, "video_assemble", &dup_manifest, &mut images).await.unwrap_err();
        assert!(dup_err.contains("duplicate_source_overlap"), "{dup_err}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
