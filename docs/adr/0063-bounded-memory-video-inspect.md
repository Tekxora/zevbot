# 0063: Bounded memory for video inspect and share

Date: 30 Dec 2026. Status: accepted.

## Context
On a server with `MemoryMax=6G`, `botd` was killed by the kernel OOM killer while the Video Editor ran the final check of a rendered video (`video_inspect`, then `share`). RSS of `botd` itself grew to about 6 GiB; child `ffmpeg` processes were not the holders. After restart, `botd` sat near 34 MiB. Retrying the same step reproduced the kill.

`video_inspect` runs pixel checks in `video_visual_checks.rs`. `bottom_cut_advisories` asked ffmpeg for full-resolution RGB frames at 4 fps and stored every frame in a `Vec`. One 1920x1080 RGB frame is 6,220,800 bytes. A 12-second synthetic 1080p file already raised `botd` RSS by 291 MiB. A few minutes of 1080p is enough to hit a 6 GiB cgroup. The same collect-all path was used for typing and recording bottom-cut checks.

`share` already streams the file. The blow-up was the inspect step that must pass before share.

## Decision
- Visual checks decode one frame at a time and drop it. Jump-back keeps only a 96x54 luma signature per sample, and stops after 24,000 samples.
- A decoded frame larger than 48 MiB is scaled down before it enters botd.
- ffmpeg and ffprobe capture in `video_qa` keeps the last 2 MiB of stdout and stderr (summaries sit at the end) and drains the rest. Render progress capture does the same for stderr.
- YouTube, TikTok and LinkedIn video upload read the file in a stream or in chunks, instead of loading the whole video into botd.

## Consequences
Inspect of a long 1080p60 video uses memory for one frame plus small signatures, not for every sampled frame. A single tool call can no longer grow `botd` to the cgroup limit on this path. Advisories stay the same for ordinary 1080p videos.
