# 0054: Heavy renders on the owner's Colab GPU

Status: accepted (2026-12-24)

## Context
The server has CPUs only. A six-minute WebGL video took over three hours to render and slowed the websites beside it. The owner has Google Colab Pro, whose API can create GPU machines.

## Decision
- `colab.rs` signs in with the owner's Google OAuth client (`colaboratory` scope), keeps the tokens sealed, and turns one machine on and off. The machine's name is saved before it is created, so a restart of ZevBot turns a forgotten one off.
- `gpu.rs` gives every bot a `gpu` tool while Colab is connected. A job packs the project inside the bot's own computer, sends it to the same paths on the machine, runs the command and brings the results back. `job status` waits for it like for any background job.
- `gpu/setup.sh` registers the NVIDIA drivers and puts a start script in front of Chrome, so existing render scripts use the GPU unchanged.
- One job runs at a time. The machine stays warm four minutes, and files it already has are not sent again. A machine is never shared between bots.
- Known render commands are refused in `job`, and in `shell` above three minutes, while the GPU is usable. When Colab has no machine, the refusal is lifted for 30 minutes and the work runs on the server.
- The month's use is estimated from machine time; new jobs stop at 180 units (`ZEV_GPU_MONTHLY_UNITS`).

## Consequences
- Bots' project files go to Google while a job runs. `.env` files, keys, `.git` and tokens are left out; nothing outside `/outputs` and `/workspace` can be sent.
- Google does not guarantee a GPU and forbids hosting or proxies on Colab, so the machine only does work that ends.
- In-house tools that run ffmpeg on the server (`video_assemble`, reels) stay there: they are short.
