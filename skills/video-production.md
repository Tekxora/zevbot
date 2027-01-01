# Video production

> Making ads, product explainers, tutorials and social videos: the brief and brand style first, word timings from the voice, a shot for every line, clean screen recordings, `video_assemble`, then a check of real frames before `share`.

## 0. The owner's brief wins
Everything below is a starting point. When the brief, the brand style or the owner's memory says something else (pacing, music level, voice speed, repeated clips, long static shots), do that. Three things always hold: no error pages in a finished video, no real customer data on screen, and no hand-written raw-frame ffmpeg pipes.

## 1. Style first
Call `content_list_styles` and read the brand's style before recording or writing code. If there is none, propose one in two lines (look, pace, voice, music, language), ask once, and save what the owner answers. Never assume a look, voice, voice speed or language. Do not ask again once they have answered. When they asked for several videos, keep going through all of them.

## 2. The voice sets the timing
- New voice: `voice_generate`. A file the owner gave: `voice_transcribe`.
- Read the phrase times with `voice_timings` before you record or cut anything.
- A line about an idea or a promise works best with motion graphics or type. A line about a feature works best with that feature live on screen, in the order it is spoken.

## 3. Motion graphics
- Centre headings with flexbox. With wide `letter-spacing`, add the same amount as left padding, or the heading sits off centre.
- Backgrounds and scrims cover the whole frame, so no edge shows across a card.
- Look at several moments of every reveal animation: stray flashes hide between the first and last frame.
- After fixing a layout, render again. Never patch an old render back in.

## 4. Screen recordings (`record_screen`)
- Before start: sign in with a demo account, close popups, cookie banners and "Restore pages?", clear old results from the screen, and use the full 1920x1080 window. To move inside a panel, scroll the panel (`browser scroll` with `ref`), not the window.
- Pass `targetDurationSec` (8 to 15) and begin the main action within 1.5 s. Do the steps in the order the voice says them.
- Typing: the empty input box must be fully visible before you start, and the text must grow frame by frame. If it appears at once, record again. Keep the shot about a second past the send, so the viewer sees it arrive.
- After stop: look at `startFramePath` and `preview_sheet`, and use `action_timeline` for exact times.

## 5. Assembly (`video_assemble`)
- Start each segment where the right screen is really visible, not only where the click happened: pages need a moment to load. A tutorial never jumps back to an earlier step.
- `kind: "ui"` keeps the full width of the page and removes the browser bar. On wide pages keep `pushInPct` small (0.02 to 0.04).
- For a panel at one side use `focus` on that side with `startZoom` 1.0 and little push-in, so neither side is cut to a sliver.
- Skip waiting time with a cut: one segment for the question, one for the answer.
- Cut in the pauses of `voice_timings`. Avoid shots under a second and words that run over a cut. Set `allowDuplicateClips` only when a repeat is wanted.
- Starting levels: voice -14 LUFS, music -26 dB with ducking, effects -18 to -22 dB. The style or the brief can change each of them.

## 6. Heavy renders run on the GPU
When the `gpu` tool is in your list, every full render goes through it, not through `job` or `shell` on the server: browser or three.js frame renders, Remotion, Blender, upscaling, long encodes.
1. Send the project folder in `files`; borrowed folders that it links to come along. Leave old renders and unused recordings out.
2. Render a short part first (5 to 10 seconds) in `gpu`, look at its frames, then run the full length in a second `gpu` call: the machine is still warm and nothing is sent twice.
3. Parallel chunks: 8 to 10 at once for plain pages and CPU work, at most 4 at once for three.js or other WebGL 3D. With more, the GPU is overloaded, 3D breaks in the middle of a chunk and the picture freezes for seconds without any error at the end. Treat a shader or context error in the log as a failed chunk, and take the `Stutter advisory` of `video_inspect` seriously. The other usual cause is a clip drawn at one fixed source time: its time must move with the scene.
4. Let the command print its progress (`12/65` per finished part) and never end it with `| tail`: that hides everything until the end.
5. Then wait: `status` with `wait` 600, again and again if needed. Packing and sending 2 GB takes a few minutes and a long 1080p60 render up to an hour; `job_started` gives the real time. Never stop, restart or report a job that is still running.
6. Bring back only the finished files in `outputs`, then check them here with `video_inspect`.
Stills and tests under 3 minutes stay in `shell`. If `gpu` says no GPU is available, run the same command with `job` here and tell the owner it will take longer.

## 7. Look before you share
- Call `video_inspect` with `timestamps` for the moments that matter: every reveal, the start, middle and end of each screen segment, each typing shot and the end card. Open the frames and `voBeatSheet` with `view_image`.
- Check: no popups or error pages, centred type, no flashes or seams, nothing cut at an edge, every picture matches the words spoken over it, no sudden loud sound.
- Act on every advisory unless the brief asked for that effect. `passed: true` only means no critical defect: if an advisory stays open, name it and say why.

## 8. Get better
Keep what you learn in memory: what the owner approved or changed, and why, per brand. Before the next video read it and apply it. A lesson about one brand is not a rule for another.

## 9. Long videos made with code: finish fast
A long video is late because of reading, repeated checks and waiting for a yes, hardly ever because of the render. When the script and voice are ready, the next thing you make is a scene.
1. **Read once.** Keep a `KIT.md` beside the shared code: every function a scene may call, its parameters, one short example, known traps, the exact render commands. If it exists, read it instead of the source files; if not, write it right after your first full reading and correct it when the kit changes. Open a source file only to change it.
2. **Reuse the kit.** Stage, lights, camera, keys, type, stamps, boards, transitions and sound mixing come from the last approved video. New for each video: script, scene order, clips, colours and the few objects only it needs. Never rebuild a set-up that works; a new version folder holds only what changes.
3. **One scene, one file.** Write 2 or 3 scenes, render a few low-resolution stills of them together, fix what is wrong, go on. Start the full-quality render of finished scenes in the background while you write the next ones. A fix renders only its own scene again.
4. **Save as you go.** After each scene add one line to `PROGRESS.md`: scene, file, start and end time, state. After a pause go on from its last line; finished scenes are not checked again.
5. **Two checks, not twenty.** Stills while a scene is made, then one full pass of section 7 on the finished file. Fix everything it shows in one round and look again only at the changed seconds. Skip frame-difference sheets, side-by-side sheets and new style samples for a style the owner already approved, unless the owner asked for them.
6. **Do not stop for a yes you have.** An approved script and style are the go for the whole video. Settle small choices yourself and list them in the final message. Ask only when the answer changes the video and nothing else can go on meanwhile.
