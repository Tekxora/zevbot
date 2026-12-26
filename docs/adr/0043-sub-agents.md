# 0043. Sub-agents beside each bot's chat

Date: 2026-12-23
Status: accepted, partly replaced by 0049

## Context

The owner wants every bot to keep talking while longer work runs: the bot answers at once,
does small jobs itself, and hands bigger ones to sub-agents that use its own model. He talks
only to the main bot. He wants to see what is running (sub-agents, video renders, deploys)
with real progress: frames done and time left. The Claude subscription setup (one warm
`claude -p` session per prompt and tool set) must keep working and must not burn the limit,
and nothing may be deleted: memory, chats and data stay as they are.

## Decision

- A new `task` tool (start, status, steer, stop). `start` runs a worker in the background and
  returns at once; the bot tells the owner in one line and ends its reply.
- A worker is the bot's own model, system prompt and tools on its own conversation, up to
  40 rounds. It has no owner-facing tools, no browser or sign-ins, no memory or routines and
  cannot start workers. Approval cards still reach the owner, and approvals count as live work
  while a worker runs. Limits: 2 workers per bot, 4 on the server.
- When a worker ends, its report is saved as a chat message with role `agent` (a small tag in
  the chat) and queued for the bot, which tells the owner the result in his language.
- `investigate` helpers and workers each get their own model session (a different system
  prompt, so a different session key), marked as sub-agent sessions. They never close the
  main session, may go up to 6 past the session cap, are evicted first, and are closed when
  the sub-agent ends. Parallel helpers no longer close each other's sessions.
- `agents.rs` keeps the running list in memory (workers, helpers, renders, host jobs) and a
  ledger table `agent_tasks` (new, additive; rows left running at a restart become stopped).
  `GET /api/agents?bot=` and `POST /api/agents/{id}/stop` serve the apps; an `agents` live event
  is sent on every change and every 3 seconds while anything runs.
- Video assembly and reel renders read ffmpeg's `-progress` output, so the list shows the
  segment, frames done of the total and an estimate of the time left. Deploys and builds show
  their step and time left from the existing host-job tracking.
- Web and Android: a button at the top right of the chat header shows only while something
  runs, with a count. It opens a dropdown (web) or sheet (app) with each item's kind, title,
  step, progress bar, frames and time left, and Stop for workers. Finished ones leave the list.
- Stop in a chat, and deleting a bot, also stop that bot's workers.
- A bot answering another bot cannot start a worker: the asking bot gets that reply only, so
  the report would never reach it. The answering bot does the work itself.
- After 3 workers in a row (report, new worker, report) with no owner message between them,
  `start` is refused until the owner writes.
- Workers and helpers on a Claude session use the same steady effort as the main loop, and
  their tokens count in Usage.
- `ZEV_AGENTS=off` turns the tool off.

## Consequences

- Long work no longer blocks the chat; the owner sees exactly what is running.
- Each worker uses the bot's model, so it uses the same subscription or key as the bot.
- A worker's own steps are in the trace, not the chat; the chat shows only the report tag and
  the bot's message about it.
