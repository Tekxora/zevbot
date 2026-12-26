# 0025: Screen recordings the bot can edit, videos in chat, short replies

Date: 15 Dec 2026. Status: proposed.

## Decision
`record_screen` is now start/stop: `start` records the bot's own screen (x11grab, 30 fps, H.264,
up to 10 minutes) after an owner approval in the browser category; `stop` ends it and copies the
MP4 to the bot's scratch output at `/outputs/recordings/`, where ffmpeg and `view_image` can use it.
A recording still running when a run ends is stopped and kept. While a recording runs, sign-in
tools (`request_login`, `login_continue`, `vault_use`, `handoff`) are refused, so a login is never
filmed; the bot signs in first and then records.

This replaces the part of ADR 0008 that sent recordings only to the owner's private Library.

Files a bot shares now post in the chat. Videos and audio play inline (web `<video>`/`<audio>`,
app `video_player`); images show as before. The download endpoint serves video and audio inline.

Bots reply like a text from a friend: short plain sentences, no headings, bold labels, arrows,
tables or code blocks for normal answers, and no server paths. Paths to shared media in a reply
are cut down to the file name. A quick status reply cut by its token cap is trimmed to its last
whole sentence.

## Why
- The Video Editor built "tutorials" from browser screenshots because recordings were 1-30 s and
  out of its reach. A tutorial needs a real recording that the bot can trim, zoom and caption.
- The owner saw a raw `/outputs/...` path and a long markdown report instead of the video.

## Guards
- Same exposure as browser screenshots, which the model already sees. Password inputs are masked
  by the browser, and sign-in steps are blocked during a recording.
- One recording per bot, hard 10-minute cap, empty recordings refused, copies never follow links.
