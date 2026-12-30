# ADR 0066: Steady prompts, paused work, call summaries and room on the server

## Context

Two days of real use were measured. Most new tokens came from three things: sessions that started
again in the middle of work (30 %), long tool output and long memories carried in every round
(50 %), and one run for every teammate's answer. Work that a usage limit cut off was reported as
done with its first sentence. A voice call left its last twelve lines in the chat. One large
render took the whole service down.

## Decision

**What a prompt costs**

- The system prompt of a run no longer holds anything that changes while bots work. What teammates
  do now comes with the message.
- `enable_tools` returns what the tools of a pack look like, and `use_tool` runs them. The list of
  tools never changes during a run, so the session and its cache go on. Checks, permissions and
  the activity line see the real tool.
- Sub-agents of a bot share one cached prompt.
- A memory over 14,000 characters goes in as an index: rules and the newest parts whole, the
  opening of the others with a number the `memory` tool opens. The file is never shortened
  (ADR 0055).
- One shell result carries at most 16,000 characters. Once a session has really read 150,000
  tokens, older steps are folded, whatever the character count guesses.
- Teammates' answers that wait together are read in one run.
- Output is counted as it grows, so the usage page shows all of it.

**Work that stops**

- Work for a teammate that the limit cut off is *paused*: no answer goes out, the card says so, and
  it starts again by itself when the limit is back.
- A bot tells how work stands only from the live state, which now holds each teammate's task and
  steps. Older messages are history.

**Voice calls**

- A call is one message (`role = call`): a small tag in the chat. A tap opens a summary of the
  whole call and every word below it. The model later reads only the summary.

**Approval cards (after ADR 0064, 0065)**

- Loops, `read`, plain variables and status commands that only read run without a card. Values
  known only at run time may name a file to list, never an option of a command that can change
  something, nor a file to open. The same check closed ways to open a key file through a variable,
  a loop or `xargs`. Deleting, money, passwords and live sites still ask.

**Room**

- With `Delegate=yes`, each bot computer has a memory limit of its own (five eighths of the
  service's, or `ZEV_COMPUTER_MEMORY_MB`). A process that is too big ends alone, and the bot is
  told why.
- Numbered pictures of old renders (100 or more in a folder) and `node_modules` next to a lock
  file are removed after a week without a change (`ZEV_TIDY_DAYS`, 0 turns it off), only under a
  bot's `work` folder and never in a project its memory names. Finished films move to the
  owner's own storage when Settings, Storage is set up.

## Consequences

`zev-rootd` and the server must be updated together: the guard's revision changed. Apps older than
this show a call as an ordinary message.
