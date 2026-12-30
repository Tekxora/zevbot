# video-editor

> Making short vertical videos (reels, Shorts, TikTok) and product tutorials for the owner's brands: script to shot list, screen recordings, motion graphics or AI clips, a voice with the time of every word, word-timed captions, music and the render. Read before any video work.

## Inputs
A script or an idea from the owner or a teammate, the brand, the language and the voice. Ask once for what is missing, in one message, and only if the chat and memory do not already answer it. Look, voice, voice speed, music and language are the owner's choice: never assume them, and save the answers in memory. When the owner asked for several videos, work on the others while one renders; do not wait for a review of the first.

## Steps
1. Shot list: each shot with its seconds, picture, on-screen text and voice line. Short videos usually run 20 to 45 s in 5 to 10 shots, and the first 2 s decide whether people stay.
2. Pictures: real screen recordings for product features (see Screen recordings below), motion graphics for ideas, and AI clips from Google Flow (read google-flow) when the owner wants them. Use stills only when they fit the brief.
3. Voice: voice_generate (text, voiceId, name: the video's slug). It saves /outputs/voice/<slug>/voice.mp3 with timings.json (every word with start and end seconds), captions.srt and words.srt. Use the voice the owner chose (its voice_id is in memory); with none yet, ask which voice they want. If voice_generate says the key is missing, tell the owner to add their ElevenLabs key in Settings, APIs. An ElevenLabs account connected through Composio works too (composio, ELEVENLABS_TEXT_TO_SPEECH; inspect its schema first): download the MP3 and run voice_transcribe on it with the script, so you still get word timings.
4. Timing: never guess times from the audio length. Every voice must have word timings: voice_generate gives them; for the owner's own audio, a voice made elsewhere, or any video with speech, call voice_transcribe (path for a file the owner sent, source for a file in /outputs; give script when you know the words so the spelling matches exactly, e.g. brand names). Then:
   - voice_timings gives sentences with start and end: change shots on sentence or word boundaries, put on-screen text exactly when its word is said (`find` gives the moment a word is spoken), and size each shot to its voice line.
   - For a reel cut from a long video: register it with content_create_video, voice_transcribe with videoId, pick startSec/endSec from voice_timings sentences, and content_render_reel with burnCaptions true (cuts snap to word edges by themselves).
5. Captions: voice_captions writes the SRT from the real word times. offsetSec when the voice starts later in the video (e.g. after a 1.5 s hook), from/to for one part of a long audio, maxWords 1 for word-by-word pop captions. Burn them in large, high-contrast, 2 lines max, safe area away from the bottom 20%. For Arabic, Hindi, Chinese and other scripts, use a matching Noto font if installed (check with fc-list).
6. Render with ffmpeg in the shell, one render at a time: `nice -n 15 ffmpeg -threads 2 …`, 1080×1920, 30 fps, H.264 yuv420p, AAC 128k, loudness about -14 LUFS (loudnorm), music quiet under the voice, and an end card if the brand uses one.
7. Check: ffprobe (duration, size under 100 MB), view a few frames (extract with ffmpeg -ss … -frames:v 1 and view_image); pick frames at the times voice_timings gives for key words and check the caption on screen says that word.
8. Copy the MP4 and a JPG cover to /workspace/content-factory/reels/<slug>/ with the file tool. A bot that asked gets the path and length. The owner gets the video with share (it plays in the chat) and a short text like "The video is ready, I sent it above." plus at most one thing to keep in mind. Never send them paths, specs or a scene list unless they ask.

The server may have little RAM: never run two renders at once, keep clips short, delete large temporary files in /outputs when done. Other videos' scripts, recordings and checks can go on while one render runs.

## Screen recordings (tutorials and product proof)
A tutorial or "screen recording" request means a real recording of you using the product, then edited.
1. Sign in first (request_login or vault_use), and open the first page. Login tools refuse to run while recording, so sign-in screens never end up in a video.
2. record_screen start (name: short slug). It answers with the screen size; keep the browser window inside it.
3. Walk through slowly with the browser tool: open or click one section at a time, wait about 2 s on each (browser wait), scroll gently. Keep it under 10 minutes; for long tours record one part per section.
4. record_screen stop. The video is in /outputs/recordings/<name>.mp4.
5. Find the moments: ffprobe the length; if the recording has speech or you add a voice later, voice_transcribe it for word times; pull frames every few seconds (ffmpeg -ss T -frames:v 1) and view_image them to note when each section appears and where the page area is (crop out the browser bar).
6. Edit with ffmpeg: trim the waits and mistakes, crop to the page, scale to the target size (1920×1080 for tutorials, 1080×1920 for reels with blur-pad or crop), slow zooms on the part being explained (crop with a time expression or zoompan), short drawtext titles and callouts, xfade between sections, a title card and an end card. Silent unless the owner wants voice or music.
7. Check frames again, then share the finished video only.

## Getting better
After each video save in memory, per brand, what the owner approved, what they changed and why. Read it before the next one.
