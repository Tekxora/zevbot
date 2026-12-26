# 0044. Live voice typing through Gemini Live

Date: 2026-12-23

## Decision

Voice typing streams the mic to the server over `GET /api/voice-live` (WebSocket, owner only,
same-origin when a browser opens it). The server relays 16 kHz mono PCM to Gemini Live
transcription (`gemini-3.5-transcribe-live`, automatic language detection, VERBATIM, a short
custom vocabulary) with the Gemini key from Settings > APIs, so the key never reaches the device.

Each finished phrase is sent back as `final`, then cleaned with the existing voice typing cleanup
(Roman Urdu for Urdu or Hindi speech, English kept as English) and sent as `clean`. After
`{"type":"stop"}` the server waits for the last phrase and sends `done` with the whole text.

The older paths stay as fallback: the web keeps recording with MediaRecorder alongside and the
app writes the PCM to a WAV file, so if Live fails midway the recording goes to
`/api/voice-typing`; with no key or no connection at the start, the browser's or phone's own
speech recognition runs as before.

## Notes

- Sessions stop at 9 minutes (Gemini allows 10).
- `ZEV_GEMINI_LIVE_URL` (only `ws://127.0.0.1:` or `wss://`) and `ZEV_GEMINI_LIVE_MODEL` exist for
  local tests and model changes.
