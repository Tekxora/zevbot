# 0039: Word timings for every voice

Date: 20 Dec 2026. Status: accepted.

## Context
The Video Editor spread caption lines evenly over the voice length (ffprobe), so captions,
cuts and shot changes drifted from what was said. The ElevenLabs key saved in Settings > APIs
was not used by the server, and audio the owner gave had no transcript with times.

## Decision
- New module `voice.rs` with four bot tools, all using the owner's ElevenLabs key:
  - `voice_generate`: `POST /v1/text-to-speech/{voice}/with-timestamps`. Character alignment is
    grouped into words. Saves `voice.mp3`, `timings.json`, `captions.srt`, `words.srt` in
    `/outputs/voice/<name>/`.
  - `voice_transcribe`: any audio or video file (owner's file in the workspace or a file in
    `/outputs`, up to 200 MB). With `script`: `POST /v1/forced-alignment` (exact words, the
    script's spelling, e.g. Roman Urdu). Without: `POST /v1/speech-to-text`, model `scribe_v2`,
    word timestamps, language auto-detected (Urdu, Hindi, English, mixed).
  - `voice_timings`: list timings, words in a time range, sentences (for cuts), `find` a phrase.
  - `voice_captions`: SRT for any range with an offset; `maxWords: 1` for word-by-word captions.
- Timings live in the `voice_timings` table. `content_videos.timing_id` links a Content Studio
  video; its transcript text is filled from the timings.
- `render_reel` snaps a cut that falls inside a word to the word's edge, and with
  `burnCaptions` burns word-timed captions for the cut (libass `subtitles` filter; skipped with
  a note if ffmpeg lacks it).
- Paid calls go through the `app` approval policy, like the website content tool.
- `content_videos` also gets the `script` and `youtube_url` columns that `content_update_video`
  already offered (it failed before), and `transcript` now writes `transcript_text`.

## Not done
No offline (Whisper) fallback: without the ElevenLabs key the tools say so and the Composio
route still makes the voice without timings.
