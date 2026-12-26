# 0020: Speed and an honest finish: PR before UI proof, a built-in preview, adaptive effort

## Context
A run on a theme and card change had the code and tests done in 21 minutes, then
spent 75 minutes on builds and previews and ended with no commit. 249 model calls: ~217k of 238k
output tokens were reasoning, the median request carried 71k tokens, 1.2 tool calls per round. 13
production builds (each after `rm -rf .next`), 44 sleep-polls (39.5 min), EADDRINUSE, and a preview
hostname that did not resolve inside the computer, so server-side fetches failed. The status reply
said "Commit + typecheck done" from a plan step the model had marked done. A Writer routine waited
21 minutes on a Google sign-in card with nobody watching, and every run started a display.

## Decision
- **Order of finishing.** Commit, push and open the pull request before any UI proof: `preview`
  is refused while the run has changed files and no PR. From the first preview attempt there are
  10 minutes (`ZEV_UI_DEADLINE_MINUTES`) to get a page on screen; then a note tells the model to
  report "UI not verified" with the reason, and further builds, servers and preview opens are
  refused. Skills (ui-testing, coding-workflow) say the same.
- **Status from events.** "Ho gaya" lists only what the runtime saw: files changed, checks with
  their exit codes (also from background jobs), successful commits, a push, the PR. Plan titles
  feed only "Baqi" and the estimate. Plan milestones need a successful command.
- **Unattended routines.** In a routine run `request_login`, `login_continue` and `handoff` return
  at once with an instruction to post one short note and finish; the routine prompt says so.
- **Lazy display.** With the broker, the display and Chrome start on the first browser call only.
- **Built-in preview** (`preview` recipe next, `preview.rs`, `server/preview/*`). In the bot's
  computer: stop old preview servers (pid files and a /proc scan, safe because the computer has
  its own pid namespace), pick two free ports, start a gateway (stub API under /api-stub with
  fixtures re-read per request, cookie for the preview user, everything else to the app) and
  `next dev` (or `mode` build: next build + start, cache kept) at low priority on two CPUs. A
  preload maps server-side fetches to the preview hostname onto the gateway and refuses the
  owner's live hosts. The tool waits up to 5 minutes for the page and returns the URL,
  the log end on failure and the API calls without a fixture. The computer has no route to the
  server's databases, or its live services, so no real data is touched.
- **Work in the open.** Shell commands that sleep to wait, builds and dev servers in the shell, and
  deleting `.next` are refused with the right tool to use; `job` status with wait is the only way
  to wait. One heavy build job per computer; builds run with nice, two CPUs and a Node memory cap.
- **Adaptive reasoning effort** (`effort.rs`). `high` for the first round, rounds before a plan,
  investigation steps, and the round after a failed action, failed job, owner message or runtime
  nudge; `low` otherwise. `ZEV_REASONING_EFFORT` pins one value, `ZEV_ADAPTIVE_EFFORT=off` sends
  none; an endpoint that rejects the field gets none until restart. The effort is in each model
  row of the action log so runs can be compared. Replay of that run: 16 of 246 rounds stay high.
- **Fewer rounds.** The prompt asks for about three actions per response; three single-read rounds
  in a row get a reminder.
- **Smaller context.** In batches of 40k reclaimable characters: reasoning of steps older than the
  last four is shortened (never removed: DeepSeek requires it back with tools), build and job logs
  older than the last two keep their end, and file views made stale by a later edit or view are
  replaced by a pointer. Replay (80 steps): 50 % fewer characters sent, late requests 64 % smaller,
  uncached characters halved.
- **Stuck calls.** A reply that has not started in 60 s (`ZEV_FIRST_TOKEN_SECONDS`) or stops
  streaming data for 60 s (keepalive comments do not count) is abandoned and asked again at once,
  without the backoff sleep. Same provider and model; no new services.

## Consequences
Runs end with a PR even when the preview fails. Fixtures are the model's job when a page needs
more data; stub misses tell it which. Reasoning quality on routine rounds is watched through the
effort field in the action log; pin `ZEV_REASONING_EFFORT=high` to undo without a deploy.
