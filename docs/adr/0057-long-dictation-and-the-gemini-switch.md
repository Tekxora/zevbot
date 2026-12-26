# 0057: Dictation of any length, and Gemini only where the owner wants it

Status: accepted (2026-12-26). Changes 0044 and 0031.

## Context
Long dictation failed: cleaning the whole text in one request took longer than the app waited. Without a Gemini key the phone's own recogniser ran, which stops after each silence and plays a chime when it starts again. The wave moved while the text was being cleaned, not while the owner spoke. He also wants a Gemini key for speech that never pays for images or videos by itself.

## Decision
- The live model is `gemini-transcribe-live-1`, then `gemini-3.5-transcribe-live` if the account can't use it. Google lists no Urdu, so Hindi and English are given as hints, then automatic detection. Bot names join the vocabulary.
- A Gemini session is replaced before its 10 minute limit, at a pause, and after a break. Audio since the last finished phrase is sent again. One dictation may last an hour.
- Text is cleaned in pieces of about 60 words, side by side. A piece that fails keeps the words as heard. A client never throws dictation away because cleaning failed.
- On the phone the recogniser's chimes stay muted for the whole dictation; streams the owner had muted stay his, and the list is on disk in case the app is killed.
- The wave moves only while recording. New words move it on phones that report no sound level.
- `gemini_media` is off by default. While it is off, `gemini_api` can't be chosen for media or put on an ad plan by a bot.
- Settings can test the key: the server opens a session and reports the model and the time.

## Consequences
- Recordings also go to Gemini first when a key is set, which spares ElevenLabs credits.
- `web/tests/voice_live_e2e.py` plays Gemini's part, breaks a session in the middle of a phrase and checks that no audio is lost.
